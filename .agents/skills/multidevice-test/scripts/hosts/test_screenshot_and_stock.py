#!/usr/bin/env python3
"""Unit tests for hosts/screenshot tool discovery and stock install container specs."""

from __future__ import annotations

import importlib.machinery
import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

HOSTS_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(HOSTS_DIR))
import lib  # noqa: E402


def load_script_module(name: str):
    path = HOSTS_DIR / name
    loader = importlib.machinery.SourceFileLoader(f"hosts_{name.replace('-', '_')}_ext", str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    assert spec is not None
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


class TestScreenshotDiscovery(unittest.TestCase):
    def setUp(self) -> None:
        self.mod = load_script_module("screenshot")

    def test_parse_args(self) -> None:
        ns = self.mod.parse_args(["thinkbook", "/tmp/out.png", "--mode", "desktop"])
        self.assertEqual(ns.host, "thinkbook")
        self.assertEqual(ns.out, Path("/tmp/out.png"))
        self.assertEqual(ns.mode, "desktop")
        ns_phone = self.mod.parse_args(["phone", "/tmp/phone.png"])
        self.assertEqual(ns_phone.host, "phone")
        with self.assertRaises(SystemExit):
            self.mod.parse_args(["tophost", "/tmp/out.png"])

    def test_discovers_grim_on_wayland(self) -> None:
        out = Path("/tmp/shot.png")
        tool, argv, env = self.mod.discover_desktop_tool(
            out,
            which=lambda t: f"/usr/bin/{t}" if t in ("grim", "import") else None,
            env={"WAYLAND_DISPLAY": "wayland-1"},
        )
        self.assertEqual(tool, "grim")
        self.assertEqual(argv, ["/usr/bin/grim", str(out)])
        self.assertEqual(env["WAYLAND_DISPLAY"], "wayland-1")

    def test_prefers_x11_tool_when_only_display_set(self) -> None:
        out = Path("/tmp/shot.png")
        with tempfile.TemporaryDirectory() as empty_rt:
            tool, argv, env = self.mod.discover_desktop_tool(
                out,
                which=lambda t: f"/usr/bin/{t}" if t in ("grim", "gnome-screenshot", "import") else None,
                env={"DISPLAY": ":0"},
                runtime_dir=Path(empty_rt),
            )
            self.assertEqual(tool, "gnome-screenshot")
            self.assertEqual(argv, ["/usr/bin/gnome-screenshot", "-f", str(out)])
            self.assertEqual(env["DISPLAY"], ":0")

    def test_discovers_imagemagick_import_fallback(self) -> None:
        out = Path("/tmp/shot.png")
        with tempfile.TemporaryDirectory() as empty_rt:
            tool, argv, _ = self.mod.discover_desktop_tool(
                out,
                which=lambda t: "/usr/bin/import" if t == "import" else None,
                env={"DISPLAY": ":0"},
                runtime_dir=Path(empty_rt),
            )
            self.assertEqual(tool, "import")
            self.assertEqual(argv, ["/usr/bin/import", "-window", "root", str(out)])

    def test_returns_none_when_no_tools_available(self) -> None:
        out = Path("/tmp/shot.png")
        with tempfile.TemporaryDirectory() as empty_rt:
            tool, argv, _ = self.mod.discover_desktop_tool(
                out,
                which=lambda _: None,
                env={},
                runtime_dir=Path(empty_rt),
            )
            self.assertIsNone(tool)
            self.assertIsNone(argv)


class TestStockContainers(unittest.TestCase):
    def test_stock_hosts_registered_as_containers(self) -> None:
        self.assertEqual(lib.STOCK_CONTAINERS, ("s1", "s2"))
        for host in ("s1", "s2"):
            self.assertTrue(lib.is_container(host))
            self.assertTrue(lib.is_stock_container(host))
            self.assertEqual(lib.normalize_host(host), host)
            self.assertEqual(lib.container_name(host), f"orbist-test-{host}")

        self.assertFalse(lib.is_stock_container("c1"))

    def test_exec_builds_docker_argv_for_stock_containers(self) -> None:
        mod = load_script_module("exec")
        with mock.patch.dict("os.environ", {"MDT_TOPHOST_SSH": "agent@dat-1"}, clear=False):
            argv_s1, _ = mod.build_exec_argv("s1", ["orbist", "--version"])
            self.assertEqual(argv_s1[-2], "agent@dat-1")
            self.assertIn("orbist-test-s1", argv_s1[-1])
            argv_s2, _ = mod.build_exec_argv("s2", ["orbist", "--version"])
            self.assertIn("orbist-test-s2", argv_s2[-1])

    def test_stock_dockerfiles_have_no_gui_libs(self) -> None:
        for node, spec in lib.STOCK_CONTAINER_SPECS.items():
            df = lib.docker_dir() / spec["dockerfile"]
            self.assertTrue(df.is_file(), f"Missing {df} for {node}")
            content = df.read_text(encoding="utf-8")
            self.assertIn(f"FROM {spec['base_image']}", content)
            self.assertIn("curl", content)
            self.assertIn("ca-certificates", content)
            for forbidden in ("libxcb", "libxkb", "libX11", "libwayland", "tailscale", "python3"):
                self.assertNotIn(forbidden, content)


if __name__ == "__main__":
    unittest.main()
