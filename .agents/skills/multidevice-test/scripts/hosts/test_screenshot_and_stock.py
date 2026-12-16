#!/usr/bin/env python3
"""Unit tests for hosts/screenshot tool discovery and stock install container specs."""

from __future__ import annotations

import importlib.machinery
import importlib.util
import json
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

    def test_only_stable_orbist_window_is_saved(self):
        window = {"class": "orbist", "mapped": True, "at": [10, 20], "size": [800, 600], "address": "0xab"}
        def grim(argv, **kwargs):
            self.assertEqual(argv[:3], ["grim", "-g", "10,20 800x600"])
            Path(argv[-1]).write_bytes(b"window")
            return {"exit_code": 0}

        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(lib, "thinkbook_env", return_value={}),
            mock.patch.object(self.mod, "_hypr_endpoint"),
            mock.patch.object(self.mod, "_hypr_request") as request,
            mock.patch.object(lib, "run_cmd", side_effect=grim) as run,
            mock.patch.object(lib, "fail_json", side_effect=SystemExit) as fail,
        ):
            out = Path(tmp) / "test.png"
            for invalid in [{}, dict(window, **{"class": "terminal"}), dict(window, hidden=True),
                            dict(window, fullscreen=2), dict(window, size=[0, 0])]:
                request.return_value = json.dumps(invalid)
                with self.assertRaises(SystemExit):
                    self.mod.capture_thinkbook(out)
                self.assertIn("Refusing full-screen", fail.call_args.args[0])
            run.assert_not_called()
            request.side_effect = [json.dumps(window), json.dumps(dict(window, at=[1, 2]))]
            with self.assertRaises(SystemExit):
                self.mod.capture_thinkbook(out)
            self.assertFalse(out.exists())
            request.side_effect = [json.dumps(window)] * 2
            self.mod.capture_thinkbook(out)
            self.assertEqual(out.read_bytes(), b"window")
            self.assertTrue(out.with_suffix(".png.capture.json").is_file())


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
            for package in ("curl", "ca-certificates", "python3"):
                self.assertRegex(content, rf"(?m)^\s+{package}\s")
            for forbidden in ("libxcb", "libxkb", "libX11", "libwayland", "tailscale"):
                self.assertNotIn(forbidden, content)


if __name__ == "__main__":
    unittest.main()
