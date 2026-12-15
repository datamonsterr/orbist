"""Readiness / auth doctor checks for multidevice-test autopilot."""

from __future__ import annotations

import getpass
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
from typing import Any, Callable

_SKILL_DIR = Path(__file__).resolve().parents[2]
_HOSTS_LIB_PATH = _SKILL_DIR / "scripts" / "hosts" / "lib.py"


def _load_hosts_lib() -> Any:
    spec = importlib.util.spec_from_file_location("mdt_hosts_lib", str(_HOSTS_LIB_PATH))
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _default_run(argv: list[str], timeout: int = 15) -> dict[str, Any]:
    try:
        proc = subprocess.run(
            argv,
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
        return {
            "exit_code": proc.returncode,
            "stdout": proc.stdout,
            "stderr": proc.stderr,
            "timed_out": False,
        }
    except subprocess.TimeoutExpired:
        return {
            "exit_code": 124,
            "stdout": "",
            "stderr": f"Command timed out after {timeout}s",
            "timed_out": True,
        }
    except FileNotFoundError as exc:
        return {
            "exit_code": 127,
            "stdout": "",
            "stderr": str(exc),
            "timed_out": False,
        }


def check_ssh_sudo(
    host: str,
    *,
    hosts_lib: Any = None,
) -> dict[str, Any]:
    hlib = hosts_lib or _load_hosts_lib()
    target = hlib.ssh_target(host)
    ok, err = hlib.check_sudo(host)
    return {
        "id": f"{host.replace('-', '')}_sudo",
        "label": f"SSH + passwordless sudo on {host} ({target})",
        "ok": bool(ok),
        "required": True,
        "detail": f"sudo -n true succeeded on {target}" if ok else err,
        "fix": "" if ok else err,
    }


def check_tailscale_operator(
    *,
    run_cmd: Callable[[list[str], int], dict[str, Any]] = _default_run,
    current_user: str | None = None,
) -> dict[str, Any]:
    user = current_user or os.environ.get("USER") or getpass.getuser()
    fix = f"sudo tailscale set --operator={user}"
    res = run_cmd(["tailscale", "debug", "prefs"], 10)
    if res["exit_code"] == 0:
        try:
            prefs = json.loads(res["stdout"])
        except json.JSONDecodeError:
            prefs = {}
        op_user = str(prefs.get("OperatorUser") or "").strip()
        if op_user == user or op_user == "root":
            return {
                "id": "tailscale_operator",
                "label": f"Tailscale operator set for {user}",
                "ok": True,
                "required": True,
                "detail": f"OperatorUser={op_user}",
                "fix": "",
            }
        # Fall back to checking serve status directly (works if already permitted)
        serve = run_cmd(["tailscale", "serve", "status", "--json"], 10)
        if serve["exit_code"] == 0:
            return {
                "id": "tailscale_operator",
                "label": f"Tailscale operator set for {user}",
                "ok": True,
                "required": True,
                "detail": f"tailscale serve status accessible (OperatorUser={op_user or 'unset'})",
                "fix": "",
            }
        return {
            "id": "tailscale_operator",
            "label": f"Tailscale operator set for {user}",
            "ok": False,
            "required": True,
            "detail": f"OperatorUser is '{op_user or 'unset'}' (expected '{user}')",
            "fix": fix,
        }
    detail = (res["stderr"] or res["stdout"]).strip() or "tailscale command failed"
    return {
        "id": "tailscale_operator",
        "label": f"Tailscale operator set for {user}",
        "ok": False,
        "required": True,
        "detail": detail,
        "fix": fix,
    }


def check_ts_authkey(*, hosts_lib: Any = None) -> dict[str, Any]:
    hlib = hosts_lib or _load_hosts_lib()
    val = hlib.load_ts_authkey()
    present = bool(val and len(val.strip()) > 0)
    return {
        "id": "ts_authkey",
        "label": "TS_AUTHKEY present (env or untracked .env)",
        "ok": present,
        "required": True,
        "detail": "present (value hidden)" if present else "TS_AUTHKEY not found in env or .env",
        "fix": ""
        if present
        else "Create a reusable ephemeral Tailscale auth key and add TS_AUTHKEY=tskey-auth-... to untracked .env",
    }


def check_gh_auth(
    *,
    run_cmd: Callable[[list[str], int], dict[str, Any]] = _default_run,
) -> dict[str, Any]:
    res = run_cmd(["gh", "auth", "status"], 15)
    ok = res["exit_code"] == 0
    combined = (res["stdout"] or res["stderr"] or "").strip()
    first_line = ""
    for ln in combined.splitlines():
        if "Logged in to" in ln:
            first_line = ln.strip()
            break
    if not first_line and combined:
        first_line = combined.splitlines()[0].strip()
    return {
        "id": "gh_auth",
        "label": "GitHub CLI (gh) authenticated",
        "ok": ok,
        "required": True,
        "detail": first_line or ("authenticated" if ok else "gh auth status failed"),
        "fix": "" if ok else "gh auth login",
    }


def check_adb(
    *,
    hosts_lib: Any = None,
    run_cmd: Callable[[list[str], int], dict[str, Any]] = _default_run,
) -> dict[str, Any]:
    hlib = hosts_lib or _load_hosts_lib()
    adb_bin = hlib.find_adb()
    if not adb_bin:
        return {
            "id": "adb",
            "label": "Android adb (optional; required for phone / J11)",
            "ok": False,
            "required": False,
            "detail": "adb not found in PATH or Android SDK",
            "fix": "Install android-tools-adb (or Android platform-tools), enable Tailscale on phone, and run `adb tcpip 5555` over USB once.",
        }
    addr = os.environ.get("ORBIST_PHONE_ADDR", hlib.PHONE_ADDR_DEFAULT).strip()
    res = run_cmd([adb_bin, "devices"], 10)
    connected = addr in res.get("stdout", "") and "device" in res.get("stdout", "")
    return {
        "id": "adb",
        "label": "Android adb (optional; required for phone / J11)",
        "ok": True,
        "required": False,
        "detail": f"adb at {adb_bin} (phone {addr}: {'connected' if connected else 'not currently connected'})",
        "fix": ""
        if connected
        else f"To test phone (J11): enable Tailscale on phone and run `{adb_bin} connect {addr}`",
    }


def check_screenshot_tool(
    *,
    which: Callable[[str], str | None] = shutil.which,
) -> dict[str, Any]:
    tools = ("grim", "gnome-screenshot", "import", "scrot", "maim")
    found = next((t for t in tools if which(t)), None)
    return {
        "id": "screenshot_tool",
        "label": "Desktop screenshot tool on thinkbook (optional; used by J12/explorer)",
        "ok": found is not None,
        "required": False,
        "detail": f"found {found}" if found else f"none of {', '.join(tools)} found",
        "fix": "" if found else "Install grim (Wayland) or gnome-screenshot / imagemagick (X11).",
    }


def run_doctor(
    *,
    desktop: bool = False,
    hosts_lib: Any = None,
    run_cmd: Callable[[list[str], int], dict[str, Any]] = _default_run,
    which: Callable[[str], str | None] = shutil.which,
    current_user: str | None = None,
) -> dict[str, Any]:
    """Run all read-only readiness checks and return structured report."""
    hlib = hosts_lib or _load_hosts_lib()
    checks = [
        check_ssh_sudo("tophost", hosts_lib=hlib),
        check_ssh_sudo("dat-home", hosts_lib=hlib),
        check_tailscale_operator(run_cmd=run_cmd, current_user=current_user),
        check_ts_authkey(hosts_lib=hlib),
        check_gh_auth(run_cmd=run_cmd),
        check_adb(hosts_lib=hlib, run_cmd=run_cmd),
        check_screenshot_tool(which=which),
    ]
    if desktop:
        locked = hlib.desktop_locked(run_cmd)
        checks.append({
            "id": "desktop_unlocked", "label": "Thinkbook graphical session",
            "required": False, "ok": locked is False,
            "detail": {True: "locked", False: "unlocked", None: "LockedHint unavailable"}[locked],
            "fix": "" if locked is False else "unlock thinkbook",
        })
    required_failed = [c for c in checks if c["required"] and not c["ok"]]
    optional_failed = [c for c in checks if not c["required"] and not c["ok"]]
    return {
        "ok": len(required_failed) == 0,
        "required_passed": sum(1 for c in checks if c["required"] and c["ok"]),
        "required_total": sum(1 for c in checks if c["required"]),
        "optional_passed": sum(1 for c in checks if not c["required"] and c["ok"]),
        "optional_total": sum(1 for c in checks if not c["required"]),
        "checks": checks,
        "action_items": [
            {"id": c["id"], "required": c["required"], "fix": c["fix"]}
            for c in [*required_failed, *optional_failed]
            if c.get("fix")
        ],
    }


def format_checklist(report: dict[str, Any]) -> str:
    """Format a doctor report as a concise human-readable checklist."""
    lines = ["Multidevice-Test Readiness Checklist", "===================================="]
    for c in report.get("checks", []):
        if c["ok"]:
            tag = "PASS"
        elif c["required"]:
            tag = "FAIL"
        else:
            tag = "WARN"
        req = "required" if c["required"] else "optional"
        lines.append(f"[{tag}] ({req}) {c['label']}: {c['detail']}")
        if not c["ok"] and c.get("fix"):
            lines.append(f"       Fix: {c['fix']}")
    status = "READY" if report.get("ok") else "ACTION REQUIRED"
    lines.append("")
    lines.append(
        f"Overall: {status} "
        f"(required {report.get('required_passed', 0)}/{report.get('required_total', 0)}, "
        f"optional {report.get('optional_passed', 0)}/{report.get('optional_total', 0)})"
    )
    return "\n".join(lines)
