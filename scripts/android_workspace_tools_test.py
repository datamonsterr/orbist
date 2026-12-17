"""Offline checks for android_workspace_tools: the loopback relay and the geometry evidence. No device, no adb."""

from __future__ import annotations

import os
import socket
import sys
import threading
import time
import unittest
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import android_workspace_tools as tools  # noqa: E402


class Upstream:
    """A loopback stand-in coordinator: sends `reply` on connect, then echoes what it reads."""

    def __init__(self, reply: bytes = b"") -> None:
        self.server = socket.create_server(("127.0.0.1", 0))
        self.port, self.reply, self.conns = self.server.getsockname()[1], reply, []
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self) -> None:
        while True:
            try:
                conn, _ = self.server.accept()
            except OSError:
                return
            self.conns.append(conn)
            threading.Thread(target=self.echo, args=(conn,), daemon=True).start()

    def echo(self, conn: socket.socket) -> None:
        try:
            conn.sendall(self.reply)
            while data := conn.recv(65536):
                conn.sendall(data)
        except OSError:
            pass
        conn.close()  # as a coordinator does once the phone hangs up

    def close(self) -> None:
        for s in (self.server, *self.conns):
            s.close()


def receive(sock: socket.socket, size: int, timeout: float = 10) -> bytes:
    sock.settimeout(timeout)
    data = bytearray()
    while len(data) < size:
        chunk = sock.recv(65536)
        if not chunk:
            break
        data.extend(chunk)
    return bytes(data)


class RelayTest(unittest.TestCase):
    def relay(self, reply: bytes = b"") -> tuple[tools.Relay, Upstream]:
        upstream = Upstream(reply)
        relay = tools.Relay(upstream.port)
        self.addCleanup(upstream.close)
        self.addCleanup(relay.close)
        return relay, upstream

    def test_bytes_pass_unchanged_both_ways_and_only_counts_are_kept(self):
        reply, ask = os.urandom(200_000), os.urandom(50_000)
        relay, _ = self.relay(reply)
        self.assertEqual(relay.listener.getsockname()[0], "127.0.0.1")
        with socket.create_connection(("127.0.0.1", relay.port)) as phone:
            self.assertEqual(receive(phone, len(reply)), reply)
            phone.sendall(ask)
            self.assertEqual(receive(phone, len(ask)), ask)
        time.sleep(0.3)
        record = relay.conns[0]
        self.assertEqual((record["down"], record["up"]), (len(reply) + len(ask), len(ask)))
        self.assertTrue(all(isinstance(v, (int, float, type(None))) for v in record.values()))
        self.assertTrue(all(isinstance(v, (int, float)) for entry in relay.sent for v in entry))
        self.assertTrue(relay.drained())
        self.assertNotIn(reply[:16].hex(), "\n".join(relay.report()))

    def test_pacing_spreads_bytes_without_long_pauses(self):
        relay, _ = self.relay(os.urandom(48 * 1024))
        relay.pace(32 * 1024)
        start = time.monotonic()
        with socket.create_connection(("127.0.0.1", relay.port)) as phone:
            self.assertEqual(len(receive(phone, 48 * 1024)), 48 * 1024)
        sent, span, gap = relay.progress(start, 1)
        self.assertEqual(sent, 48 * 1024)
        self.assertGreater(span, 1.0)  # about 1.5 s at 32 KiB/s
        self.assertLess(gap, 0.5)

    def test_silence_holds_both_ways_until_release(self):
        relay, upstream = self.relay()
        with socket.create_connection(("127.0.0.1", relay.port)) as phone:
            until(lambda: upstream.conns and relay.live())
            relay.silence()
            silent = time.monotonic()
            phone.sendall(b"held ask")
            phone.settimeout(1.0)
            with self.assertRaises(socket.timeout):
                phone.recv(10)
            self.assertEqual(relay.progress(silent)[0], 0)
            relay.release()
            self.assertEqual(receive(phone, 8), b"held ask")

    def test_new_connections_are_counted_and_close_frees_everything(self):
        relay, _ = self.relay(b"x")
        for _ in range(2):
            with socket.create_connection(("127.0.0.1", relay.port)) as phone:
                self.assertEqual(receive(phone, 1), b"x")
        self.assertEqual(relay.accepted, 2)
        until(lambda: not relay.live())
        held = socket.create_connection(("127.0.0.1", relay.port))
        self.addCleanup(held.close)
        until(lambda: relay.live())
        relay.close()
        held.settimeout(5)
        self.assertIn(held.recv(10), (b"", b"x"))
        with self.assertRaises(OSError):
            socket.create_connection(("127.0.0.1", relay.port), timeout=2).close()
        self.assertTrue(any("closed +" in line for line in relay.report()))


def until(check, timeout: float = 5):
    deadline = time.monotonic() + timeout
    while not check():
        if time.monotonic() > deadline:
            raise AssertionError("timed out")
        time.sleep(0.05)


@dataclass
class Bounds:
    x: int
    y: int
    right: int
    bottom: int

    @property
    def width(self):
        return self.right - self.x

    @property
    def height(self):
        return self.bottom - self.y

    @property
    def center(self):
        return (self.x + self.right) // 2, (self.y + self.bottom) // 2


@dataclass
class Node:
    tag: str
    box: tuple
    text: str = ""
    content_desc: str = ""
    enabled: bool = True
    focused: bool = False
    editable: bool = False
    bounds: Bounds = field(init=False)

    def __post_init__(self):
        self.bounds = Bounds(*self.box)


@dataclass
class Snap:
    nodes: list

    def by_id(self, tag):
        return next((n for n in self.nodes if n.tag == tag), None)


# 1280x720 landscape at 320 dpi (2 px a dp): status bar on top, navigation bar on the right, keyboard from y 400.
WINDOW = """
    InsetsSource type=ITYPE_STATUS_BAR frame=[0,0][1280,48] visible=true
    InsetsSource type=ITYPE_NAVIGATION_BAR frame=[1184,0][1280,720] visible=true
    InsetsSource type=ITYPE_NAVIGATION_BAR frame=[0,1184][720,1280] visible=true
    InsetsSource type=ITYPE_IME frame=[0,300][1184,720] visibleFrame=[0,400][1184,720] visible=true
    InsetsSource type=ITYPE_CLIMATE_BAR frame=[0,0][0,0] visible=false
"""
FOOT = [Node("record-foot", (0, 200, 1184, 400)), Node("steer-box", (16, 220, 900, 320)),
        Node("steer-task", (920, 220, 1020, 320)), Node("crew-stop", (1040, 220, 1140, 320))]
TARGETS = {"steer-box": (44, 44), "steer-task": (48, 48), "crew-stop": (48, 48)}


class GeometryTest(unittest.TestCase):
    def test_insets_keep_visible_frames_inside_the_display(self):
        ime, bars, any_source = tools.insets(WINDOW, 1280, 720)
        self.assertEqual(ime, (0, 400, 1184, 720))  # visibleFrame wins over frame
        self.assertEqual(bars, [(0, 0, 1280, 48), (1184, 0, 1280, 720)])  # the portrait frame is stale
        self.assertTrue(any_source)
        self.assertEqual(tools.insets("no sources here", 1280, 720), (None, [], False))
        hidden = WINDOW.replace("visibleFrame=[0,400][1184,720] visible=true", "visible=false")
        self.assertIsNone(tools.insets(hidden, 1280, 720)[0])

    def test_measure_passes_controls_above_the_keyboard(self):
        seen = tools.measure(Snap(FOOT), WINDOW, 1280, 720, 320, TARGETS, keyboard=True)
        self.assertEqual(seen["crew-stop"], (1040, 220, 1140, 320))
        self.assertEqual(seen["ime"], (0, 400, 1184, 720))

    def test_measure_lists_every_problem(self):
        nodes = [FOOT[0], Node("steer-box", (16, 220, 900, 420)), Node("steer-task", (920, 220, 1000, 320)),
                 Node("crew-stop", (1150, 220, 1250, 320), enabled=False)]
        with self.assertRaises(tools.Geometry) as raised:
            tools.measure(Snap(nodes), WINDOW, 1280, 720, 320, TARGETS, keyboard=True)
        text = str(raised.exception)
        for expected in ("steer-box (16, 220, 900, 420) reaches below the IME top 400",
                         "steer-task (920, 220, 1000, 320) is 40x50dp, under 48x48dp (clipped)",
                         "crew-stop (1150, 220, 1250, 320) overlaps the system bar (1184, 0, 1280, 720)",
                         "crew-stop (1150, 220, 1250, 320) is outside record-foot", "crew-stop is disabled"):
            self.assertIn(expected, text)
        with self.assertRaisesRegex(tools.Geometry, "steer-task is not on screen"):
            tools.measure(Snap(FOOT[:2]), WINDOW, 1280, 720, 320, {"steer-task": (48, 48)}, keyboard=False)

    def test_measure_needs_a_real_keyboard_and_insets(self):
        without_ime = "\n".join(line for line in WINDOW.splitlines() if "IME" not in line)
        with self.assertRaisesRegex(tools.Geometry, "no visible IME inset"):
            tools.measure(Snap(FOOT), without_ime, 1280, 720, 320, TARGETS, keyboard=True)
        tools.measure(Snap(FOOT), without_ime, 1280, 720, 320, TARGETS, keyboard=False)
        fullscreen = WINDOW.replace("visibleFrame=[0,400]", "visibleFrame=[0,40]")
        with self.assertRaisesRegex(tools.Geometry, "fullscreen extract mode"):
            tools.measure(Snap(FOOT), fullscreen, 1280, 720, 320, TARGETS, keyboard=True)
        with self.assertRaises(tools.NoInsets):
            tools.measure(Snap(FOOT), "", 1280, 720, 320, TARGETS, keyboard=False)

    def test_display_rotation_focus_and_reach_words(self):
        self.assertEqual(tools.display("Physical size: 1080x2400\nOverride size: 720x1280",
                                       "Physical density: 420\nOverride density: 320"), (720, 1280, 320))
        self.assertEqual(tools.display("Physical size: 720x1280", "Physical density: 320"), (720, 1280, 320))
        self.assertIsNone(tools.display("", "Physical density: 320"))
        self.assertEqual(tools.rotation('<?xml version="1.0"?><hierarchy rotation="1"><node/></hierarchy>'), 1)
        self.assertIsNone(tools.rotation("<nothing/>"))
        box = Node("steer-box", (0, 0, 100, 100))
        field_node = Node("", (10, 10, 90, 90), focused=True, editable=True)
        self.assertTrue(tools.field_focused(Snap([box, field_node]), "steer-box"))
        self.assertFalse(tools.field_focused(Snap([box, Node("", (200, 0, 300, 100), focused=True, editable=True)]),
                                             "steer-box"))
        self.assertFalse(tools.field_focused(Snap([]), "steer-box"))
        line = [Node("reach-line", (0, 0, 400, 40)), Node("", (10, 5, 200, 35), text="Out of reach"),
                Node("", (210, 5, 390, 35), content_desc="last contact 14:05")]
        self.assertEqual(tools.reach_words(Snap(line)), "Out of reach last contact 14:05")
        self.assertIsNone(tools.reach_words(Snap(line[1:])))


if __name__ == "__main__":
    unittest.main()
