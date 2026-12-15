"""Unified cross-platform mobile DeviceDriver powered by `callstack/agent-device` + ADB/iOS helpers.

Architecture (most efficient path combining public repos + native tooling):
- Primary automation layer: `agent-device` (MIT, Callstack — same engine behind T3 Code & e2e.com).
  Handles Android physical/emulator AND iOS physical/simulator through one CLI with `--settle`,
  semantic selectors (`id="..."`, `@eN`, `text="..."`), `snapshot --json`, `screenshot`,
  `orientation`, `settings`, `keyboard`, and `batch`.
- Android transport layer (ADB): USB auto-discovery, Tailscale/Wi-Fi TCP-IP (`adb connect`),
  `adb tcpip 5555`, `adb reverse` (zero-firewall USB loopback to `orbist-mobile`), `pm clear`,
  `dumpsys notification`, and direct ADB fallback when `agent-device` is unavailable.
- Future iOS layer: `agent-device` on macOS (local or SSH `ORBIST_IOS_MAC_HOST`) with CoreDevice /
  XCUITest runner signing (`AGENT_DEVICE_IOS_TEAM_ID`), plus Linux USB probe via `libimobiledevice`.
"""

from __future__ import annotations

from abc import ABC, abstractmethod
from dataclasses import dataclass, asdict
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import time
import xml.etree.ElementTree as ET
from typing import Any

from . import config

_BOUNDS_RE = re.compile(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]")
_SIZE_RE = re.compile(r"(?:Override|Physical)\s+size:\s*(\d+)x(\d+)")
_DENSITY_RE = re.compile(r"(?:Override|Physical)\s+density:\s*(\d+)")
_IME_FRAME_RE = re.compile(r"mFrame=\[(\d+),(\d+)\]\[(\d+),(\d+)\]")


@dataclass(frozen=True)
class Rect:
    x: int
    y: int
    width: int
    height: int

    @property
    def right(self) -> int:
        return self.x + self.width

    @property
    def bottom(self) -> int:
        return self.y + self.height

    @property
    def center(self) -> tuple[int, int]:
        return (self.x + self.width // 2, self.y + self.height // 2)

    def to_dict(self) -> dict[str, int]:
        return {"x": self.x, "y": self.y, "width": self.width, "height": self.height}


@dataclass(frozen=True)
class SnapshotNode:
    ref: str
    resource_id: str
    text: str
    content_desc: str
    class_name: str
    package: str
    bounds: Rect
    clickable: bool
    editable: bool
    enabled: bool
    focused: bool
    checked: bool

    @property
    def short_id(self) -> str:
        if "/" in self.resource_id:
            return self.resource_id.split("/", 1)[1]
        return self.resource_id

    @property
    def label(self) -> str:
        return self.text or self.content_desc or self.short_id

    def to_dict(self) -> dict[str, Any]:
        d = asdict(self)
        d["short_id"] = self.short_id
        d["bounds"] = self.bounds.to_dict()
        return d


@dataclass(frozen=True)
class Snapshot:
    platform: str
    viewport: Rect
    density: int
    orientation: str
    keyboard: Rect | None
    nodes: tuple[SnapshotNode, ...]
    raw_xml: str = ""
    backend: str = "adb"

    def by_id(self, tag: str) -> SnapshotNode | None:
        for node in self.nodes:
            if node.short_id == tag or node.resource_id == tag:
                return node
        return None

    def all_by_id_prefix(self, prefix: str) -> list[SnapshotNode]:
        return [n for n in self.nodes if n.short_id.startswith(prefix)]

    def by_ref(self, ref: str) -> SnapshotNode | None:
        norm = ref if ref.startswith("@") else f"@{ref}"
        for node in self.nodes:
            if node.ref == norm:
                return node
        return None

    def by_text(self, pattern: str, *, exact: bool = False) -> SnapshotNode | None:
        pat = pattern.lower()
        for node in self.nodes:
            hay_t = node.text.lower()
            hay_d = node.content_desc.lower()
            if exact:
                if hay_t == pat or hay_d == pat:
                    return node
            else:
                if pat in hay_t or pat in hay_d:
                    return node
        return None

    def to_dict(self) -> dict[str, Any]:
        return {
            "platform": self.platform,
            "backend": self.backend,
            "viewport": self.viewport.to_dict(),
            "density": self.density,
            "orientation": self.orientation,
            "keyboard": self.keyboard.to_dict() if self.keyboard else None,
            "node_count": len(self.nodes),
            "nodes": [n.to_dict() for n in self.nodes],
        }


def parse_agent_device_snapshot(
    payload: dict[str, Any],
    *,
    platform: str,
    fallback_viewport: Rect | None = None,
    density: int = 440,
    orientation: str | None = None,
    keyboard: Rect | None = None,
) -> Snapshot:
    """Parse `agent-device snapshot --json` envelope into a normalized Snapshot."""
    data = payload.get("data", payload) if isinstance(payload, dict) else {}
    raw_nodes = data.get("nodes") or data.get("elements") or []
    vp_raw = data.get("viewport") or {}
    nodes: list[SnapshotNode] = []
    max_x, max_y = 0, 0
    for idx, n in enumerate(raw_nodes, 1):
        if not isinstance(n, dict):
            continue
        r = n.get("rect") or n.get("bounds") or {}
        x = int(r.get("x", 0))
        y = int(r.get("y", 0))
        w = int(r.get("width", 0))
        h = int(r.get("height", 0))
        max_x = max(max_x, x + w)
        max_y = max(max_y, y + h)
        ref_raw = str(n.get("ref") or f"e{idx}")
        ref = ref_raw if ref_raw.startswith("@") else f"@{ref_raw}"
        res_id = str(n.get("identifier") or n.get("resourceId") or n.get("id") or "")
        text = str(n.get("text") or n.get("label") or n.get("value") or "")
        desc = str(n.get("contentDesc") or n.get("hint") or n.get("accessibilityLabel") or "")
        role = str(n.get("role") or n.get("kind") or n.get("type") or "")
        role_low = role.lower()
        editable = bool(n.get("editable")) or any(
            tok in role_low for tok in ("text-field", "text-view", "edittext", "textfield")
        )
        clickable = (
            bool(n["clickable"])
            if "clickable" in n
            else (
                bool(n["hittable"])
                if "hittable" in n
                else (role_low in ("button", "checkbox", "radiobutton", "switch", "link", "text-field", "textfield"))
            )
        )
        nodes.append(
            SnapshotNode(
                ref=ref,
                resource_id=res_id,
                text=text,
                content_desc=desc,
                class_name=role,
                package=str(n.get("bundleId") or n.get("package") or ""),
                bounds=Rect(x, y, w, h),
                clickable=clickable,
                editable=editable,
                enabled=bool(n.get("enabled", True)),
                focused=bool(n.get("focused", False)),
                checked=bool(n.get("checked", n.get("selected", False))),
            )
        )
    if vp_raw and vp_raw.get("width") and vp_raw.get("height"):
        vp = Rect(int(vp_raw.get("x", 0)), int(vp_raw.get("y", 0)), int(vp_raw["width"]), int(vp_raw["height"]))
    elif fallback_viewport is not None:
        vp = fallback_viewport
    else:
        vp = Rect(0, 0, max_x or (393 if platform == "ios" else 1080), max_y or (852 if platform == "ios" else 2400))
    orient = orientation or ("landscape" if vp.width > vp.height else "portrait")
    return Snapshot(
        platform=platform,
        viewport=vp,
        density=density,
        orientation=orient,
        keyboard=keyboard,
        nodes=tuple(nodes),
        backend="agent-device",
    )


def parse_uiautomator_xml(
    xml_text: str,
    *,
    viewport: Rect | None = None,
    density: int = 440,
    orientation: str = "portrait",
    keyboard: Rect | None = None,
) -> Snapshot:
    """Parse Android `uiautomator dump` XML into a normalized Snapshot."""
    nodes: list[SnapshotNode] = []
    max_x, max_y = 0, 0
    if xml_text.strip():
        start = xml_text.find("<?xml")
        if start == -1:
            start = xml_text.find("<hierarchy")
        clean_xml = xml_text[start:] if start >= 0 else xml_text
        end = clean_xml.rfind("</hierarchy>")
        if end >= 0:
            clean_xml = clean_xml[: end + len("</hierarchy>")]
        root = ET.fromstring(clean_xml)
        idx = 0
        for elem in root.iter("node"):
            raw_bounds = elem.attrib.get("bounds", "")
            m = _BOUNDS_RE.match(raw_bounds)
            if not m:
                continue
            x1, y1, x2, y2 = (int(m.group(1)), int(m.group(2)), int(m.group(3)), int(m.group(4)))
            w, h = max(0, x2 - x1), max(0, y2 - y1)
            max_x = max(max_x, x2)
            max_y = max(max_y, y2)
            res_id = elem.attrib.get("resource-id", "")
            text = elem.attrib.get("text", "")
            desc = elem.attrib.get("content-desc", "")
            cls = elem.attrib.get("class", "")
            pkg = elem.attrib.get("package", "")
            clickable = elem.attrib.get("clickable") == "true"
            focused = elem.attrib.get("focused") == "true"
            enabled = elem.attrib.get("enabled", "true") == "true"
            checked = elem.attrib.get("checked") == "true"
            editable = "EditText" in cls or elem.attrib.get("editable") == "true"
            if not (res_id or text or desc or clickable or editable or focused):
                continue
            idx += 1
            nodes.append(
                SnapshotNode(
                    ref=f"@e{idx}",
                    resource_id=res_id,
                    text=text,
                    content_desc=desc,
                    class_name=cls,
                    package=pkg,
                    bounds=Rect(x1, y1, w, h),
                    clickable=clickable,
                    editable=editable,
                    enabled=enabled,
                    focused=focused,
                    checked=checked,
                )
            )
    vp = viewport or Rect(0, 0, max_x or 1080, max_y or 2400)
    return Snapshot(
        platform="android",
        viewport=vp,
        density=density,
        orientation=orientation,
        keyboard=keyboard,
        nodes=tuple(nodes),
        raw_xml=xml_text,
        backend="adb",
    )


def escape_adb_text(text: str) -> str:
    escaped = text.replace("\\", "\\\\")
    for ch in ('"', "'", "`", "$", "&", "|", ";", "<", ">", "(", ")", "*", "?", "~"):
        escaped = escaped.replace(ch, f"\\{ch}")
    return escaped.replace(" ", "%s")


def find_agent_device() -> str | None:
    return shutil.which("agent-device")


def list_adb_devices(adb: str) -> list[dict[str, str]]:
    res = config.run_cmd([adb, "devices", "-l"], timeout=10)
    if res["exit_code"] != 0:
        return []
    devices: list[dict[str, str]] = []
    for line in res["stdout"].splitlines()[1:]:
        parts = line.strip().split()
        if len(parts) < 2:
            continue
        serial, state = parts[0], parts[1]
        meta: dict[str, str] = {"serial": serial, "state": state}
        for tok in parts[2:]:
            if ":" in tok:
                k, v = tok.split(":", 1)
                meta[k] = v
        meta["transport"] = "tcpip" if ":" in serial else "usb"
        devices.append(meta)
    return devices


class DeviceDriver(ABC):
    platform: str
    transport: str
    serial: str
    backend: str = "adb"

    @abstractmethod
    def info(self) -> dict[str, Any]: ...

    @abstractmethod
    def install(self, artifact_path: Path) -> None: ...

    @abstractmethod
    def clear_data(self) -> None: ...

    @abstractmethod
    def launch(self) -> None: ...

    @abstractmethod
    def force_stop(self) -> None: ...

    @abstractmethod
    def open_url(self, url: str) -> None: ...

    @abstractmethod
    def snapshot(self) -> Snapshot: ...

    @abstractmethod
    def screenshot(self, out_path: Path) -> int: ...

    @abstractmethod
    def tap_xy(self, x: int, y: int) -> None: ...

    @abstractmethod
    def type_text(self, text: str) -> None: ...

    @abstractmethod
    def press_key(self, key: str) -> None: ...

    @abstractmethod
    def swipe(self, x1: int, y1: int, x2: int, y2: int, duration_ms: int = 250) -> None: ...

    @abstractmethod
    def set_orientation(self, orientation: str) -> None: ...

    @abstractmethod
    def set_dark_mode(self, dark: bool) -> None: ...

    @abstractmethod
    def notifications_dump(self) -> str: ...

    @abstractmethod
    def collect_logs(self, out_path: Path, *, lines: int = 400) -> int: ...

    def close(self) -> None:
        return None

    def wait_for(
        self,
        *,
        tag: str | None = None,
        text: str | None = None,
        timeout: float = 12.0,
        poll: float = 0.35,
    ) -> tuple[Snapshot, SnapshotNode]:
        deadline = time.monotonic() + timeout
        last_snap: Snapshot | None = None
        while True:
            snap = self.snapshot()
            last_snap = snap
            node = snap.by_id(tag) if tag else (snap.by_text(text) if text else None)
            if node is not None:
                return snap, node
            if time.monotonic() >= deadline:
                target = f"tag={tag}" if tag else f"text={text}"
                visible_tags = [n.short_id for n in last_snap.nodes if n.short_id][:25]
                raise TimeoutError(f"Timed out after {timeout:.1f}s waiting for {target}. Visible tags: {visible_tags}")
            time.sleep(poll)

    def tap_tag(self, tag: str, *, timeout: float = 10.0) -> SnapshotNode:
        _, node = self.wait_for(tag=tag, timeout=timeout)
        x, y = node.bounds.center
        self.tap_xy(x, y)
        return node

    def tap_text(self, text: str, *, timeout: float = 10.0) -> SnapshotNode:
        _, node = self.wait_for(text=text, timeout=timeout)
        x, y = node.bounds.center
        self.tap_xy(x, y)
        return node

    def fill_tag(self, tag: str, text: str, *, timeout: float = 10.0) -> SnapshotNode:
        node = self.tap_tag(tag, timeout=timeout)
        time.sleep(0.25)
        self.type_text(text)
        return node


class AndroidDriver(DeviceDriver):
    """Direct ADB driver for Android (USB preferred, Tailscale/Wi-Fi TCP-IP fallback)."""

    platform = "android"
    backend = "adb"

    def __init__(self, serial: str, adb_bin: str | None = None, *, package: str = config.ANDROID_PACKAGE) -> None:
        self.adb = adb_bin or config.find_adb()
        if not self.adb:
            raise RuntimeError("adb not found. Run `.agents/skills/mobile-test/scripts/doctor`.")
        self.serial = serial
        self.package = package
        self.transport = "tcpip" if ":" in serial else "usb"
        self._reversed_ports: list[int] = []

    @classmethod
    def connect_auto(cls, *, serial: str | None = None, addr: str | None = None) -> "AndroidDriver":
        adb = config.find_adb()
        if not adb:
            raise RuntimeError("adb not found in PATH or ~/.local/share/android-sdk/platform-tools.")
        if serial:
            return cls(serial, adb)
        devices = list_adb_devices(adb)
        usb_ready = [d for d in devices if d["state"] == "device" and d["transport"] == "usb"]
        if usb_ready:
            return cls(usb_ready[0]["serial"], adb)
        tcp_ready = [d for d in devices if d["state"] == "device" and d["transport"] == "tcpip"]
        if tcp_ready:
            return cls(tcp_ready[0]["serial"], adb)
        target = (addr or config.phone_addr()).strip()
        res = config.run_cmd([adb, "connect", target], timeout=12)
        if res["exit_code"] == 0 and (
            "connected to" in res["stdout"].lower() or "already connected" in res["stdout"].lower()
        ):
            state = config.run_cmd([adb, "-s", target, "get-state"], timeout=8)
            if state["exit_code"] == 0 and state["stdout"].strip() == "device":
                return cls(target, adb)
        unauth = [d for d in devices if d["state"] == "unauthorized"]
        if unauth:
            raise RuntimeError(
                f"Device {unauth[0]['serial']} is unauthorized. Unlock the Redmi Note 14 and tap 'Allow USB debugging'."
            )
        raise RuntimeError(
            f"No Android device connected via USB and could not reach {target} over Tailscale/Wi-Fi. "
            "Plug in Redmi Note 14 via USB (enable USB debugging) or enable Tailscale + `adb tcpip 5555`."
        )

    def _run(self, *args: str, timeout: int = 30, check: bool = True) -> dict[str, Any]:
        res = config.run_cmd([self.adb, "-s", self.serial, *args], timeout=timeout)
        if check and res["exit_code"] != 0:
            detail = (res["stderr"] or res["stdout"]).strip()
            raise RuntimeError(f"adb {' '.join(args)} failed (exit {res['exit_code']}): {detail}")
        return res

    def _shell(self, *args: str, timeout: int = 25, check: bool = True) -> str:
        return self._run("shell", *args, timeout=timeout, check=check)["stdout"]

    def info(self) -> dict[str, Any]:
        props = {}
        for key, prop in (
            ("model", "ro.product.model"),
            ("manufacturer", "ro.product.manufacturer"),
            ("android_release", "ro.build.version.release"),
            ("sdk_int", "ro.build.version.sdk"),
            ("abi", "ro.product.cpu.abi"),
        ):
            props[key] = self._shell("getprop", prop, timeout=10, check=False).strip()
        vp, density = self._display_metrics()
        return {
            "platform": self.platform,
            "backend": self.backend,
            "serial": self.serial,
            "transport": self.transport,
            "package": self.package,
            "viewport": vp.to_dict(),
            "density": density,
            **props,
        }

    def _display_metrics(self) -> tuple[Rect, int]:
        wm_size = self._shell("wm", "size", timeout=8, check=False)
        wm_density = self._shell("wm", "density", timeout=8, check=False)
        sizes = _SIZE_RE.findall(wm_size)
        w, h = (int(sizes[-1][0]), int(sizes[-1][1])) if sizes else (1080, 2400)
        densities = _DENSITY_RE.findall(wm_density)
        density = int(densities[-1]) if densities else 440
        rot = self._current_rotation()
        if rot in (1, 3) and h > w:
            w, h = h, w
        elif rot in (0, 2) and w > h:
            w, h = h, w
        return Rect(0, 0, w, h), density

    def _current_rotation(self) -> int:
        out = self._shell("dumpsys", "input", timeout=8, check=False)
        m = re.search(r"SurfaceOrientation:\s*(\d)", out)
        if m:
            return int(m.group(1))
        out2 = self._shell("settings", "get", "system", "user_rotation", timeout=5, check=False).strip()
        return int(out2) if out2.isdigit() else 0

    def keyboard_rect(self) -> Rect | None:
        out = self._shell("dumpsys", "window", "windows", timeout=10, check=False)
        in_ime = False
        visible = False
        frame: Rect | None = None
        for line in out.splitlines():
            if "Window #" in line and "InputMethod" in line:
                in_ime = True
                visible = False
                frame = None
                continue
            if in_ime and "Window #" in line:
                break
            if in_ime:
                if "mHasSurface=true" in line or "isOnScreen=true" in line or "mViewVisibility=0x0" in line:
                    visible = True
                m = _IME_FRAME_RE.search(line)
                if m:
                    x1, y1, x2, y2 = (int(m.group(1)), int(m.group(2)), int(m.group(3)), int(m.group(4)))
                    if y2 > y1 and x2 > x1:
                        frame = Rect(x1, y1, x2 - x1, y2 - y1)
        return frame if visible else None

    def enable_tcpip(self, port: int = 5555) -> str:
        self._run("tcpip", str(port), timeout=15)
        ip = self.wlan_ip()
        return f"{ip}:{port}" if ip else f"<phone-ip>:{port}"

    def wlan_ip(self) -> str | None:
        out = self._shell("ip", "-4", "addr", "show", "wlan0", timeout=8, check=False)
        m = re.search(r"inet\s+(\d+\.\d+\.\d+\.\d+)/", out)
        return m.group(1) if m else None

    def reverse_port(self, port: int) -> None:
        self._run("reverse", f"tcp:{port}", f"tcp:{port}", timeout=10)
        if port not in self._reversed_ports:
            self._reversed_ports.append(port)

    def clear_reverses(self) -> None:
        for port in list(self._reversed_ports):
            self._run("reverse", "--remove", f"tcp:{port}", timeout=8, check=False)
        self._reversed_ports.clear()

    def wake_and_keep_awake(self) -> None:
        self._shell("input", "keyevent", "KEYCODE_WAKEUP", timeout=8, check=False)
        self._shell("wm", "dismiss-keyguard", timeout=8, check=False)
        self._shell("svc", "power", "stayon", "usb", timeout=8, check=False)

    def install(self, artifact_path: Path) -> None:
        apk = artifact_path.resolve()
        if not apk.is_file():
            raise FileNotFoundError(f"APK not found: {apk}")
        self._run("install", "-r", "-t", "-g", str(apk), timeout=120)

    def grant_notifications(self) -> None:
        self._shell("pm", "grant", self.package, "android.permission.POST_NOTIFICATIONS", timeout=10, check=False)

    def clear_data(self) -> None:
        self._shell("pm", "clear", self.package, timeout=15)

    def launch(self) -> None:
        self._shell("am", "start", "-W", "-n", f"{self.package}/{config.ANDROID_ACTIVITY}", timeout=20)

    def force_stop(self) -> None:
        self._shell("am", "force-stop", self.package, timeout=10)

    def open_url(self, url: str) -> None:
        self._shell("am", "start", "-W", "-a", "android.intent.action.VIEW", "-d", shlex.quote(url), self.package, timeout=20)

    def snapshot(self) -> Snapshot:
        xml_text = ""
        res = config.run_cmd([self.adb, "-s", self.serial, "exec-out", "uiautomator", "dump", "/dev/tty"], timeout=15)
        if res["exit_code"] == 0 and "<hierarchy" in res["stdout"]:
            xml_text = res["stdout"]
        else:
            self._shell("uiautomator", "dump", "/sdcard/orbist-ui-dump.xml", timeout=20)
            xml_text = self._shell("cat", "/sdcard/orbist-ui-dump.xml", timeout=15)
        vp, density = self._display_metrics()
        rot = self._current_rotation()
        orientation = "landscape" if rot in (1, 3) else "portrait"
        kb = self.keyboard_rect()
        return parse_uiautomator_xml(xml_text, viewport=vp, density=density, orientation=orientation, keyboard=kb)

    def screenshot(self, out_path: Path) -> int:
        out_path.parent.mkdir(parents=True, exist_ok=True)
        proc = subprocess.run(
            [self.adb, "-s", self.serial, "exec-out", "screencap", "-p"],
            capture_output=True,
            timeout=25,
        )
        if proc.returncode != 0 or not proc.stdout.startswith(b"\x89PNG\r\n\x1a\n"):
            err = proc.stderr.decode("utf-8", "replace").strip()
            raise RuntimeError(f"screencap failed on {self.serial}: {err or 'invalid PNG output'}")
        out_path.write_bytes(proc.stdout)
        return len(proc.stdout)

    def tap_xy(self, x: int, y: int) -> None:
        self._shell("input", "tap", str(int(x)), str(int(y)), timeout=12)

    def type_text(self, text: str) -> None:
        self._shell("input", "text", escape_adb_text(text), timeout=15)

    def press_key(self, key: str) -> None:
        mapping = {
            "back": "KEYCODE_BACK",
            "enter": "KEYCODE_ENTER",
            "home": "KEYCODE_HOME",
            "escape": "KEYCODE_ESCAPE",
            "tab": "KEYCODE_TAB",
            "del": "KEYCODE_DEL",
        }
        self._shell("input", "keyevent", mapping.get(key.lower(), key), timeout=10)

    def swipe(self, x1: int, y1: int, x2: int, y2: int, duration_ms: int = 250) -> None:
        self._shell("input", "swipe", str(x1), str(y1), str(x2), str(y2), str(duration_ms), timeout=15)

    def set_orientation(self, orientation: str) -> None:
        self._shell("settings", "put", "system", "accelerometer_rotation", "0", timeout=8)
        self._shell("settings", "put", "system", "user_rotation", "1" if orientation.lower() == "landscape" else "0", timeout=8)
        time.sleep(0.6)

    def restore_auto_rotation(self) -> None:
        self._shell("settings", "put", "system", "accelerometer_rotation", "1", timeout=8, check=False)

    def set_dark_mode(self, dark: bool) -> None:
        self._shell("cmd", "uimode", "night", "yes" if dark else "no", timeout=10)
        time.sleep(0.4)

    def notifications_dump(self) -> str:
        return self._shell("dumpsys", "notification", "--noredact", timeout=15, check=False)

    def collect_logs(self, out_path: Path, *, lines: int = 400) -> int:
        out_path.parent.mkdir(parents=True, exist_ok=True)
        res = self._run("logcat", "-d", "-t", str(lines), timeout=20, check=False)
        cleaned = config.redact(res["stdout"])
        out_path.write_text(cleaned, encoding="utf-8")
        return len(cleaned.splitlines())


class AgentDeviceDriver(DeviceDriver):
    """Unified Android + iOS driver backed by Callstack's `agent-device` CLI.

    Gives us cross-platform `--settle` interactions, semantic selectors (`id="..."`),
    fast snapshots, batch execution, and first-class iOS CoreDevice/XCUITest support.
    On Android, composes an `AndroidDriver` sidecar for ADB-only operations (`adb reverse`,
    `pm clear`, `dumpsys notification`, `dumpsys window` keyboard bounds).
    """

    backend = "agent-device"

    def __init__(
        self,
        *,
        platform: str,
        serial: str,
        app_id: str | None = None,
        session: str | None = None,
        agent_device_bin: str | None = None,
        mac_host: str | None = None,
        adb_sidecar: AndroidDriver | None = None,
    ) -> None:
        self.platform = platform
        self.serial = serial
        self.app_id = app_id or (config.IOS_BUNDLE_ID if platform == "ios" else config.ANDROID_PACKAGE)
        self.session = session or f"orbist-{platform}-{os.getpid()}"
        self.mac_host = mac_host or (os.environ.get("ORBIST_IOS_MAC_HOST") if platform == "ios" else None) or None
        self.bin = agent_device_bin or find_agent_device() or "agent-device"
        self.adb_sidecar = adb_sidecar
        self.transport = f"ssh:{self.mac_host}" if self.mac_host else (adb_sidecar.transport if adb_sidecar else "usb")
        self._opened = False

    def _target_args(self) -> list[str]:
        args = ["--session", self.session, "--platform", self.platform]
        if self.platform == "android" and self.serial:
            args += ["--serial", self.serial]
        elif self.platform == "ios" and self.serial:
            args += ["--udid", self.serial]
        return args

    def _exec(self, args: list[str], *, timeout: int = 45, parse_json: bool = True) -> dict[str, Any]:
        argv = [self.bin, *args, *self._target_args()]
        if parse_json and "--json" not in argv:
            argv.append("--json")
        if self.mac_host:
            argv = ["ssh", "-o", "BatchMode=yes", self.mac_host, *argv]
        res = config.run_cmd(argv, timeout=timeout)
        if res["exit_code"] != 0:
            detail = (res["stderr"] or res["stdout"]).strip()
            raise RuntimeError(f"agent-device {' '.join(args[:3])} failed (exit {res['exit_code']}): {detail[-800:]}")
        if not parse_json:
            return {"stdout": res["stdout"]}
        raw = res["stdout"].strip()
        if not raw:
            return {}
        try:
            return json.loads(raw)
        except json.JSONDecodeError:
            # Handle any trailing non-JSON log lines by slicing outermost JSON object
            s, e = raw.find("{"), raw.rfind("}")
            if s >= 0 and e > s:
                return json.loads(raw[s : e + 1])
            return {"raw": raw}

    def info(self) -> dict[str, Any]:
        base = self.adb_sidecar.info() if self.adb_sidecar else {
            "platform": self.platform,
            "serial": self.serial,
            "transport": self.transport,
            "package": self.app_id,
        }
        base["backend"] = self.backend
        base["session"] = self.session
        return base

    def install(self, artifact_path: Path) -> None:
        if self.adb_sidecar:
            self.adb_sidecar.install(artifact_path)
            return
        self._exec(["install", str(artifact_path.resolve())], timeout=180)

    def clear_data(self) -> None:
        if self.adb_sidecar:
            self.adb_sidecar.clear_data()
            self._opened = False
            return
        if self._opened:
            self.force_stop()

    def launch(self) -> None:
        self._exec(["open", self.app_id], timeout=45)
        self._opened = True

    def force_stop(self) -> None:
        if self.adb_sidecar:
            self.adb_sidecar.force_stop()
            return
        self._exec(["close"], timeout=20)
        self._opened = False

    def open_url(self, url: str) -> None:
        if self.adb_sidecar:
            self.adb_sidecar.open_url(url)
            self._opened = True
            return
        self._exec(["open", self.app_id, url], timeout=45)
        self._opened = True

    def snapshot(self) -> Snapshot:
        try:
            payload = self._exec(["snapshot", "-i"], timeout=25)
            vp, density, kb = None, 440, None
            orient = None
            if self.adb_sidecar:
                vp, density = self.adb_sidecar._display_metrics()
                kb = self.adb_sidecar.keyboard_rect()
                orient = "landscape" if vp.width > vp.height else "portrait"
            return parse_agent_device_snapshot(
                payload,
                platform=self.platform,
                fallback_viewport=vp,
                density=density,
                orientation=orient,
                keyboard=kb,
            )
        except Exception:
            if self.adb_sidecar:
                return self.adb_sidecar.snapshot()
            raise

    def screenshot(self, out_path: Path) -> int:
        out_path.parent.mkdir(parents=True, exist_ok=True)
        if self.adb_sidecar and not self.mac_host:
            # Direct adb exec-out screencap is ~150ms with zero daemon hop
            return self.adb_sidecar.screenshot(out_path)
        self._exec(["screenshot", str(out_path.resolve())], timeout=30)
        return out_path.stat().st_size if out_path.is_file() else 0

    def tap_tag(self, tag: str, *, timeout: float = 10.0) -> SnapshotNode:
        _, node = self.wait_for(tag=tag, timeout=timeout)
        try:
            self._exec(["press", f'id="{tag}"', "--settle"], timeout=20)
            return node
        except Exception:
            if self.snapshot().by_id(tag) is None:
                return node
            self.tap_xy(*node.bounds.center)
            return node

    def fill_tag(self, tag: str, text: str, *, timeout: float = 10.0) -> SnapshotNode:
        _, node = self.wait_for(tag=tag, timeout=timeout)
        try:
            self._exec(["fill", f'id="{tag}"', text, "--settle"], timeout=25)
            return node
        except Exception:
            self.tap_xy(*node.bounds.center)
            time.sleep(0.25)
            self.type_text(text)
            return node

    def tap_xy(self, x: int, y: int) -> None:
        if self.adb_sidecar:
            self.adb_sidecar.tap_xy(x, y)
            return
        self._exec(["press", str(int(x)), str(int(y)), "--settle"], timeout=20)

    def type_text(self, text: str) -> None:
        if self.adb_sidecar:
            self.adb_sidecar.type_text(text)
            return
        self._exec(["type", text], timeout=20)

    def press_key(self, key: str) -> None:
        if key.lower() == "back":
            try:
                self._exec(["back", "--settle"], timeout=15)
                return
            except Exception:
                pass
        if self.adb_sidecar:
            self.adb_sidecar.press_key(key)
            return
        self._exec(["keyboard", key], timeout=15)

    def swipe(self, x1: int, y1: int, x2: int, y2: int, duration_ms: int = 250) -> None:
        if self.adb_sidecar:
            self.adb_sidecar.swipe(x1, y1, x2, y2, duration_ms)
            return
        self._exec(["swipe", str(x1), str(y1), str(x2), str(y2)], timeout=20)

    def set_orientation(self, orientation: str) -> None:
        if self.adb_sidecar:
            self.adb_sidecar.set_orientation(orientation)
            return
        self._exec(["orientation", orientation.lower()], timeout=15)

    def set_dark_mode(self, dark: bool) -> None:
        if self.adb_sidecar:
            self.adb_sidecar.set_dark_mode(dark)
            return
        self._exec(["settings", "appearance", "dark" if dark else "light"], timeout=15)

    def notifications_dump(self) -> str:
        return self.adb_sidecar.notifications_dump() if self.adb_sidecar else ""

    def collect_logs(self, out_path: Path, *, lines: int = 400) -> int:
        if self.adb_sidecar:
            return self.adb_sidecar.collect_logs(out_path, lines=lines)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        res = self._exec(["logs"], timeout=20, parse_json=False)
        cleaned = config.redact("\n".join(res.get("stdout", "").splitlines()[-lines:]))
        out_path.write_text(cleaned, encoding="utf-8")
        return len(cleaned.splitlines())

    def close(self) -> None:
        if self._opened:
            try:
                self._exec(["close"], timeout=15)
            except Exception:
                pass
            self._opened = False
        if self.adb_sidecar:
            self.adb_sidecar.clear_reverses()
            self.adb_sidecar.restore_auto_rotation()


def probe_ios_devices(*, mac_host: str | None = None) -> list[dict[str, Any]]:
    """Probe connected iOS physical devices & simulators via agent-device, xcrun, or Linux libimobiledevice."""
    host = mac_host or os.environ.get("ORBIST_IOS_MAC_HOST") or None
    found: list[dict[str, Any]] = []
    ad = find_agent_device()
    if ad and (host or shutil.which("xcrun")):
        prefix = ["ssh", "-o", "BatchMode=yes", host] if host else []
        res = config.run_cmd([*prefix, ad, "devices", "--platform", "ios", "--json"], timeout=15)
        if res["exit_code"] == 0 and res["stdout"].strip().startswith("{"):
            try:
                data = json.loads(res["stdout"])
                for dev in data.get("data", {}).get("devices", data.get("devices", [])):
                    found.append(
                        {
                            "udid": dev.get("id") or dev.get("udid", ""),
                            "name": dev.get("name", "iOS Device"),
                            "mode": "agent-device",
                            "booted": dev.get("booted", True),
                            "host": host or "local",
                        }
                    )
            except json.JSONDecodeError:
                pass
    idevice_id = shutil.which("idevice_id")
    if idevice_id and not found:
        res = config.run_cmd([idevice_id, "-l"], timeout=8)
        if res["exit_code"] == 0:
            for line in res["stdout"].splitlines():
                udid = line.strip()
                if udid:
                    found.append({"udid": udid, "name": "iOS USB Device", "mode": "libimobiledevice", "host": "local"})
    return found


def connect_driver(
    *,
    platform: str = "auto",
    serial: str | None = None,
    addr: str | None = None,
    use_agent_device: bool = True,
) -> DeviceDriver:
    """Auto-select and connect the fastest available driver for Android or iOS."""
    if platform in ("auto", "android"):
        try:
            adb_drv = AndroidDriver.connect_auto(serial=serial, addr=addr)
            if use_agent_device and find_agent_device():
                return AgentDeviceDriver(
                    platform="android",
                    serial=adb_drv.serial,
                    adb_sidecar=adb_drv,
                )
            return adb_drv
        except Exception:
            if platform == "android":
                raise
    if platform in ("auto", "ios"):
        ios_devs = probe_ios_devices()
        if serial:
            return AgentDeviceDriver(platform="ios", serial=serial)
        if ios_devs:
            return AgentDeviceDriver(platform="ios", serial=ios_devs[0]["udid"])
        raise RuntimeError(
            "No iOS device/simulator reachable. Connect an iPhone to macOS with Xcode 27.1 "
            "(or set ORBIST_IOS_MAC_HOST=<mac-ssh-host>) and run `.agents/skills/mobile-test/scripts/setup-device ios`."
        )
    raise RuntimeError(f"Unsupported platform: {platform}")
