"""Standard-library helpers for scripts/test-android-workspace's slow-read and crew-landscape scenarios.

Relay passes the phone's TLS bytes through a loopback relay untouched: it counts, paces or holds them, never reads
or keeps them. The geometry helpers turn a uiautomator snapshot and `dumpsys window` text into evidence that controls
sit inside the display, clear of the system bars and above a real keyboard. Nothing here needs a device;
android_workspace_tools_test.py checks it offline.
"""

from __future__ import annotations

import re
import socket
import threading
import time


class Relay:
    """Loopback TCP relay between the phone's reversed port and a private coordinator. It counts and paces the
    coordinator's bytes toward the phone, and holds both directions while silenced; it never reads them."""

    CAP = 8 << 20  # bytes held for the phone before the coordinator is made to wait

    def __init__(self, upstream: int) -> None:
        self.upstream = upstream
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.listener.settimeout(0.5)
        self.port = self.listener.getsockname()[1]
        self.cond = threading.Condition()
        self.rate: int | None = None
        self.open, self.closed = True, False
        self.accepted = 0
        self.held = 0  # bytes from the coordinator not yet given to the phone
        self.born = time.monotonic()
        self.sent: list[tuple[float, int, int]] = []  # (when, bytes, connection) given to the phone
        self.conns: list[dict] = []  # per connection: id, opened, closed, up and down byte counts; never contents
        self.sockets: set[socket.socket] = set()
        threading.Thread(target=self.accept, daemon=True).start()

    # Controls ----------------------------------------------------------------------------------------------------

    def pace(self, rate: int | None) -> None:
        with self.cond:
            self.rate = rate
            self.cond.notify_all()

    def silence(self) -> None:
        with self.cond:
            self.open = False
            self.cond.notify_all()

    def release(self) -> None:
        with self.cond:
            self.open = True
            self.cond.notify_all()

    def close(self) -> None:
        with self.cond:
            self.closed = True
            self.cond.notify_all()
            sockets, self.sockets = list(self.sockets), set()
        for s in (self.listener, *sockets):
            for end in (lambda: s.shutdown(socket.SHUT_RDWR), s.close):
                try:  # shutdown wakes accept, or a pump blocked reading the socket
                    end()
                except OSError:
                    pass

    # Readings ----------------------------------------------------------------------------------------------------

    def progress(self, since: float, conn: int | None = None) -> tuple[int, float, float]:
        """Bytes given to the phone since then (on one connection when named), the span they took and the longest
        pause between them."""
        with self.cond:
            times = [(t, n) for t, n, c in self.sent if t >= since and conn in (None, c)]
        if not times:
            return 0, 0.0, 0.0
        stamps = [t for t, _ in times]
        return sum(n for _, n in times), stamps[-1] - stamps[0], max(
            (b - a for a, b in zip(stamps, stamps[1:])), default=0.0)

    def drained(self) -> bool:
        with self.cond:
            return self.held == 0

    def live(self) -> list[dict]:
        with self.cond:
            return [dict(c) for c in self.conns if c["closed"] is None]

    def report(self) -> list[str]:
        """One line per connection: when it opened and closed, bytes each way and the longest pause toward the phone.
        Times are seconds since the relay started; nothing of the contents."""
        def at(t):
            return "open" if t is None else f"+{t - self.born:.1f}s"
        lines = []
        with self.cond:
            for c in self.conns:
                stamps = [t for t, _, cid in self.sent if cid == c["id"]]
                gap = max((b - a for a, b in zip(stamps, stamps[1:])), default=0.0)
                lines.append(f"relay connection {c['id']}: opened {at(c['opened'])}, closed {at(c['closed'])}, "
                             f"{c['down']} B to the phone, {c['up']} B to the computer, "
                             f"longest pause to the phone {gap:.1f}s")
        return lines

    # Plumbing ----------------------------------------------------------------------------------------------------

    def accept(self) -> None:
        while not self.closed:
            try:
                phone, _ = self.listener.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            with self.cond:
                if self.closed:
                    phone.close()
                    return
                self.accepted += 1
                self.sockets.add(phone)
                record = {"id": self.accepted, "opened": time.monotonic(), "closed": None, "down": 0, "up": 0}
                self.conns.append(record)
            threading.Thread(target=self.serve, args=(phone, record), daemon=True).start()

    def gate(self, extra=lambda: True) -> bool:
        """Waits while silenced; false once the relay closes."""
        with self.cond:
            self.cond.wait_for(lambda: self.closed or (self.open and extra()))
            return not self.closed

    def serve(self, phone: socket.socket, record: dict) -> None:
        try:
            self.pump(phone, record)
        finally:
            with self.cond:
                record["closed"] = time.monotonic()

    def pump(self, phone: socket.socket, record: dict) -> None:
        if not self.gate():
            phone.close()
            return
        try:
            host = socket.create_connection(("127.0.0.1", self.upstream), timeout=10)
            host.settimeout(None)
        except OSError:
            phone.close()
            return
        with self.cond:
            self.sockets.add(host)
        pending, ended = bytearray(), threading.Event()

        def up() -> None:
            try:
                while (data := phone.recv(65536)) and self.gate():
                    host.sendall(data)
                    with self.cond:
                        record["up"] += len(data)
                if self.gate():
                    host.shutdown(socket.SHUT_WR)
            except OSError:
                pass

        def read() -> None:
            try:
                while self.gate(lambda: len(pending) < self.CAP) and (data := host.recv(65536)):
                    with self.cond:
                        pending.extend(data)
                        self.held += len(data)
                        self.cond.notify_all()
            except OSError:
                pass
            finally:
                ended.set()
                with self.cond:
                    self.cond.notify_all()

        def write() -> None:
            try:
                while True:
                    with self.cond:
                        self.cond.wait_for(lambda: self.closed or (self.open and pending) or (ended.is_set() and not pending))
                        if self.closed or not pending:
                            break
                        rate = self.rate
                        size = len(pending) if rate is None else max(1, rate // 10)
                        chunk = bytes(pending[:size])
                        del pending[:size]
                    phone.sendall(chunk)
                    with self.cond:
                        self.held -= len(chunk)
                        record["down"] += len(chunk)
                        self.sent.append((time.monotonic(), len(chunk), record["id"]))
                    if rate:
                        time.sleep(len(chunk) / rate)
                phone.shutdown(socket.SHUT_WR)
            except OSError:
                pass
            finally:
                with self.cond:
                    self.held -= len(pending)
                    pending.clear()

        pumps = [threading.Thread(target=f, daemon=True) for f in (up, read, write)]
        for pump in pumps:
            pump.start()
        for pump in pumps:
            pump.join()
        for s in (phone, host):
            with self.cond:
                self.sockets.discard(s)
            try:
                s.close()
            except OSError:
                pass


def reach_words(snap) -> str | None:
    """The reach line's words, or None while it is not shown (In reach)."""
    line = snap.by_id("reach-line")
    if not line:
        return None
    b = line.bounds
    inside = [n for n in snap.nodes if b.x <= n.bounds.center[0] <= b.right and b.y <= n.bounds.center[1] <= b.bottom]
    return " ".join(w for n in inside for w in (n.text, n.content_desc) if w).strip()


# Geometry evidence -------------------------------------------------------------------------------------------------

BOX = r"\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]"
SOURCE = re.compile(r"InsetsSource\b.*?\btype=(\w+)(.*)")
KINDS = {"ime": "ime", "ITYPE_IME": "ime", "navigationBars": "bar", "ITYPE_NAVIGATION_BAR": "bar",
         "statusBars": "bar", "ITYPE_STATUS_BAR": "bar"}


class Geometry(Exception):
    """A control is clipped, off the display, under a system bar or the keyboard; the message lists every problem."""


class NoInsets(Geometry):
    """The phone reports no InsetsSource in dumpsys window: Android 11+ (API 30) is needed for this evidence."""


def display(wm_size: str, wm_density: str) -> tuple[int, int, int] | None:
    """The effective (override, else physical) width, height and density from `wm size` and `wm density`."""
    def effective(text: str, pattern: str) -> list[str]:
        values = dict(re.findall(r"(Physical|Override) \w+: " + pattern, text))
        return (values.get("Override") or values.get("Physical") or "").split("x")
    size, dpi = effective(wm_size, r"(\d+x\d+)"), effective(wm_density, r"(\d+)")
    return (int(size[0]), int(size[1]), int(dpi[0])) if len(size) == 2 and dpi[0] else None


def insets(text: str, width: int, height: int):
    """(top-most visible IME frame or None, visible bar frames, whether any InsetsSource was seen)."""
    ime, bars, any_source = set(), set(), False
    for line in text.splitlines():
        found = SOURCE.search(line)
        if not found:
            continue
        any_source = True
        kind, rest = KINDS.get(found.group(1)), found.group(2)
        if not kind or not re.search(r"(?<![A-Za-z])visible=true", rest):
            continue
        frame = (kind == "ime" and re.search(r"visibleFrame=" + BOX, rest)) or re.search(r"(?<![A-Za-z])frame=" + BOX, rest)
        if not frame:
            continue
        box = tuple(map(int, frame.groups()))
        left, top, right, bottom = box
        if right <= left or bottom <= top or left < 0 or top < 0 or right > width or bottom > height:
            continue  # empty, or a stale frame from the other orientation
        (ime if kind == "ime" else bars).add(box)
    return (min(ime, key=lambda b: b[1]) if ime else None), sorted(bars), any_source


def rotation(xml: str) -> int | None:
    found = re.search(r'<hierarchy\b[^>]*\brotation="(\d)"', xml)
    return int(found.group(1)) if found else None


def measure(snap, dump: str, width: int, height: int, density: int, targets: dict, keyboard: bool,
            area: str = "record-foot", serial: str = "<serial>") -> dict:
    """Checks each target's real bounds against the display, the bars, the IME and its minimum (width, height) in dp;
    returns what it saw or raises Geometry (NoInsets when the phone cannot report insets)."""
    ime, bars, any_source = insets(dump, width, height)
    if not any_source:
        raise NoInsets("this phone reports no InsetsSource in dumpsys window (system insets API missing, Android 11+ "
                       f"needed); repro: adb -s {serial} shell dumpsys window | grep InsetsSource")
    problems, seen = [], {"display": [width, height], "density": density, "ime": ime, "bars": bars}
    if keyboard and ime is None:
        problems.append(f"no visible IME inset; repro: adb -s {serial} shell dumpsys window | grep 'type=ime'")
    if keyboard and ime and ime[1] <= max((b[3] for b in bars if b[1] == 0 and b[2] - b[0] > b[3] - b[1]), default=0):
        problems.append(f"the IME covers the whole screen (fullscreen extract mode): {ime}")
    holder = snap.by_id(area)
    for tag, (min_w, min_h) in targets.items():
        node = snap.by_id(tag)
        if node is None:
            problems.append(f"{tag} is not on screen")
            continue
        b = node.bounds
        box = (b.x, b.y, b.right, b.bottom)
        seen[tag] = box
        px = density / 160
        if b.width < min_w * px - 1 or b.height < min_h * px - 1:
            problems.append(f"{tag} {box} is {b.width / px:.0f}x{b.height / px:.0f}dp, under {min_w}x{min_h}dp (clipped)")
        if b.x < 0 or b.y < 0 or b.right > width or b.bottom > height:
            problems.append(f"{tag} {box} leaves the {width}x{height} display")
        for bar in bars:
            if b.x < bar[2] and bar[0] < b.right and b.y < bar[3] and bar[1] < b.bottom:
                problems.append(f"{tag} {box} overlaps the system bar {bar}")
        if keyboard and ime and b.bottom > ime[1]:
            problems.append(f"{tag} {box} reaches below the IME top {ime[1]}")
        if holder and not (holder.bounds.x <= b.x and holder.bounds.y <= b.y
                           and b.right <= holder.bounds.right and b.bottom <= holder.bounds.bottom):
            problems.append(f"{tag} {box} is outside {area}")
        if tag != "steer-box" and not node.enabled:
            problems.append(f"{tag} is disabled")
    if problems:
        raise Geometry("; ".join(problems))
    return seen


def field_focused(snap, tag: str) -> bool:
    """The tagged field, or an editable node inside it, holds input focus."""
    box = snap.by_id(tag)
    if not box:
        return False

    def inside(node) -> bool:
        x, y = node.bounds.center
        return box.bounds.x <= x <= box.bounds.right and box.bounds.y <= y <= box.bounds.bottom
    return box.focused or any(n.focused and n.editable and inside(n) for n in snap.nodes)
