"""Unit tests for scripts/doctor output shape and readiness checks."""

from __future__ import annotations

import json
from pathlib import Path
import sys
import types
import unittest

SKILL_DIR = Path(__file__).resolve().parents[1]
SCRIPTS_DIR = SKILL_DIR / "scripts"
sys.path.insert(0, str(SCRIPTS_DIR))

from lib.explore_doctor import format_checklist, run_doctor  # noqa: E402


def _fake_hosts_lib(*, sudo_ok: dict[str, bool], ts_key: str | None, adb: str | None):
    mod = types.SimpleNamespace()
    mod.PHONE_ADDR_DEFAULT = "100.91.255.106:5555"
    mod.ssh_target = lambda h: "agent@dat-1" if h == "tophost" else "dat-home"
    mod.check_sudo = lambda h: (True, "") if sudo_ok.get(h, True) else (False, f"sudo failed on {h}")
    mod.load_ts_authkey = lambda: ts_key
    mod.find_adb = lambda: adb
    return mod


class DoctorTests(unittest.TestCase):
    def test_graphical_lock_hint_when_desktop_planned(self):
        from lib.explore_doctor import _load_hosts_lib
        hlib = _fake_hosts_lib(sudo_ok={}, ts_key=None, adb=None)
        hlib.desktop_locked = _load_hosts_lib().desktop_locked
        for hint in ("yes", "no"):
            def run(argv, timeout):
                out = ""
                if argv[:2] == ["loginctl", "show-user"]:
                    out = "7"
                elif argv[0] == "loginctl":
                    self.assertEqual(argv[1:], ["show-session", "7", "-p", "LockedHint", "--value"])
                    out = hint
                return dict(exit_code=0, stdout=out, stderr="")

            report = run_doctor(hosts_lib=hlib, run_cmd=run, desktop=True)
            self.assertEqual(report["checks"][-1]["ok"], hint == "no")
            self.assertEqual("unlock thinkbook" in format_checklist(report), hint == "yes")

    def test_doctor_all_required_pass_optional_adb_missing(self) -> None:
        hlib = _fake_hosts_lib(
            sudo_ok={"tophost": True, "dat-home": True},
            ts_key="tskey-auth-super-secret-value-12345",
            adb=None,
        )

        def fake_run(argv, timeout=15):
            if argv[:3] == ["tailscale", "debug", "prefs"]:
                return {"exit_code": 0, "stdout": json.dumps({"OperatorUser": "alice"}), "stderr": ""}
            if argv[:3] == ["gh", "auth", "status"]:
                return {"exit_code": 0, "stdout": "Logged in to github.com account alice", "stderr": ""}
            return {"exit_code": 1, "stdout": "", "stderr": "unexpected"}

        report = run_doctor(
            hosts_lib=hlib,
            run_cmd=fake_run,
            which=lambda tool: "/usr/bin/grim" if tool == "grim" else None,
            current_user="alice",
        )
        self.assertTrue(report["ok"])
        self.assertEqual(report["required_passed"], 5)
        self.assertEqual(report["required_total"], 5)
        self.assertEqual(report["optional_passed"], 1)
        self.assertEqual(report["optional_total"], 2)

        serialized = json.dumps(report)
        self.assertNotIn("tskey-auth-super-secret-value-12345", serialized)

        checklist = format_checklist(report)
        self.assertIn("[PASS] (required)", checklist)
        self.assertIn("[WARN] (optional)", checklist)
        self.assertIn("Overall: READY", checklist)

    def test_doctor_fails_when_required_check_fails(self) -> None:
        hlib = _fake_hosts_lib(
            sudo_ok={"tophost": True, "dat-home": False},
            ts_key=None,
            adb="/usr/bin/adb",
        )

        def fake_run(argv, timeout=15):
            if argv[:3] == ["tailscale", "debug", "prefs"]:
                return {"exit_code": 0, "stdout": json.dumps({"OperatorUser": ""}), "stderr": ""}
            if argv[:3] == ["tailscale", "serve", "status"]:
                return {"exit_code": 1, "stdout": "", "stderr": "denied"}
            if argv[:3] == ["gh", "auth", "status"]:
                return {"exit_code": 1, "stdout": "", "stderr": "not logged in"}
            if argv[0] == "/usr/bin/adb":
                return {"exit_code": 0, "stdout": "List of devices attached\n", "stderr": ""}
            return {"exit_code": 1, "stdout": "", "stderr": ""}

        report = run_doctor(
            hosts_lib=hlib,
            run_cmd=fake_run,
            which=lambda _: None,
            current_user="alice",
        )
        self.assertFalse(report["ok"])
        self.assertEqual(report["required_passed"], 1)
        self.assertGreaterEqual(len(report["action_items"]), 4)
        checklist = format_checklist(report)
        self.assertIn("[FAIL] (required)", checklist)
        self.assertIn("Overall: ACTION REQUIRED", checklist)


if __name__ == "__main__":
    unittest.main()
