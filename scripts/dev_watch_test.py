"""Focused tests for scripts/dev-watch."""

from pathlib import Path
import runpy
import tempfile
import unittest

watch = runpy.run_path(str(Path(__file__).with_name("dev-watch")))


class DevWatchTest(unittest.TestCase):
    def test_options_and_passthrough(self):
        options, args = watch["arguments"](["--release", "--prefix", "/tmp/dev", "--", "--debug"])
        self.assertTrue(options.release)
        self.assertEqual(options.prefix, Path("/tmp/dev"))
        self.assertEqual(args, ["--debug"])
        options, args = watch["arguments"](["--debug"])
        self.assertFalse(options.release)
        self.assertEqual(options.prefix, Path.home() / ".local")
        self.assertEqual(args, ["--debug"])

    def test_source_changes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            paths = ["Cargo.toml", "Cargo.lock", "crates/desktop/src/main.rs", "src/lib.rs"]
            for name in paths + ["crates/target/out", "src/.git/index", "target/debug/orbist"]:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
            before = watch["snapshot"](root)
            self.assertEqual(set(before), set(map(Path, paths)))
            (root / "Cargo.lock").unlink()
            self.assertNotEqual(before, watch["snapshot"](root))

    def test_only_desktop_and_its_service(self):
        role = watch["role"]
        data = Path("/home/test/data")
        self.assertEqual(role(["--debug"], data), "desktop")
        service = ["--headless", "remote", "--name", "This computer", "--state", str(data)]
        self.assertEqual(role(service, data), "service")
        self.assertIsNone(role(service, Path("/elsewhere")))
        self.assertIsNone(role(["--headless", "coordinator"], data))
        self.assertIsNone(role(["--snapshot", "state"], data))
