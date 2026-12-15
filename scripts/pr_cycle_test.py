"""Exercise pr-cycle with a local gh stub."""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

CLI = Path(__file__).with_name("pr-cycle")
START = "2026-01-01T00:00:00Z"


class PrCycleTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        gh = Path(temp.name) / "gh"
        gh.write_text("""#!/bin/sh
case "$*" in
    "pr view 1 --json createdAt,mergedAt") merged='"2026-01-01T00:03:00Z"' ;;
    "pr view 4 --json createdAt,mergedAt") merged='"2026-01-01T00:02:01Z"' ;;
    "pr view 2 --json createdAt,mergedAt") merged=null ;;
    "pr view 3 --json createdAt,mergedAt") merged='"2026-01-01T00:00:30Z"' ;;
    *) exit 1 ;;
esac
printf '{"createdAt":"2026-01-01T00:01:00Z","mergedAt":%s}\\n' "$merged"
""")
        gh.chmod(0o755)
        self.env = dict(os.environ, PATH=temp.name + os.pathsep + os.environ["PATH"])

    def cycle(self, *args):
        return subprocess.run([CLI, *args], env=self.env, capture_output=True, text=True)

    def test_mixed_with_offset(self):
        result = self.cycle("1=2026-01-01T07:00:00+07:00", f"2={START}", f"4={START}")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [
            "#1 instruction_to_pr=60s pr_to_merge=120s total=180s",
            "#2 unmerged",
            "#4 instruction_to_pr=60s pr_to_merge=61s total=121s",
            "completed=2 mean=150.5s half_target=75.25s",
        ])

    def test_all_unmerged(self):
        result = self.cycle(f"2={START}")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [
            "#2 unmerged",
            "completed=0 mean=n/a half_target=n/a",
        ])

    def test_bad_input(self):
        for arg in ("1", f"x={START}", "1=bad", "1=2026-01-01T00:00:00"):
            with self.subTest(arg=arg):
                self.assertNotEqual(self.cycle(arg).returncode, 0)

    def test_invalid_chronology(self):
        for arg in ("1=2026-01-01T00:02:00Z", f"3={START}"):
            with self.subTest(arg=arg):
                self.assertNotEqual(self.cycle(arg).returncode, 0)


if __name__ == "__main__":
    unittest.main()
