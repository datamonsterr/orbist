"""Unit tests for scripts/merge-findings validation and merging."""

from __future__ import annotations

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SKILL_DIR = Path(__file__).resolve().parents[1]
SCRIPTS_DIR = SKILL_DIR / "scripts"
sys.path.insert(0, str(SCRIPTS_DIR))

from lib.explore_merge import (  # noqa: E402
    FindingsValidationError,
    merge_into_round,
    validate_explorer_output,
    validate_triage_finding,
)


class MergeFindingsTests(unittest.TestCase):
    def test_explorer_merges_into_triage_by_cause_or_loader_error(self):
        error = "libc.so.6: version `GLIBC_2.38' not found"
        triage = {"title": "Build headless against older glibc", "journey_id": "J01",
                  "root_cause_key": "headless-glibc", "evidence": ["debian: " + error]}
        for key, detail, count in [("Headless GLIBC", "different", 1),
                                   ("loader", error, 1), ("loader", error.replace("38", "39"), 2)]:
            run = validate_explorer_output(dict(goal="install", status="fail", steps_taken=1,
                time_to_goal_s=1, friction=[dict(kind="bug", severity="high", title="Installer failed",
                what_happened="Cannot run", expected="Runs", root_cause_key=key,
                evidence=["tophost: " + detail])]))
            data, _ = merge_into_round({}, triage_findings=[triage], explorer_runs=[run])
            self.assertEqual(len(data["findings"]), count)
            if count == 1:
                self.assertEqual(data["findings"][0]["title"], triage["title"])
                self.assertIn("tophost: " + detail, data["findings"][0]["evidence"])
                earlier, _ = merge_into_round({}, explorer_runs=[run])
                later, _ = merge_into_round(earlier, triage_findings=[triage])
                self.assertEqual(later["findings"], data["findings"])

    def test_validate_explorer_output_pass_and_friction(self) -> None:
        raw = {
            "goal": "connect-three",
            "status": "fail",
            "steps_taken": 9,
            "time_to_goal_s": 142,
            "transcript": "explore/connect-three/transcript.jsonl",
            "screenshots": ["explore/connect-three/screenshots/01.png"],
            "friction": [
                {
                    "kind": "docs",
                    "severity": "high",
                    "title": "Install docs omit headless flag",
                    "what_happened": "Running installer on headless server failed looking for X11.",
                    "expected": "N08: headless install succeeds without GUI libraries.",
                    "evidence": ["explore/connect-three/transcript.jsonl#L3"],
                }
            ],
        }
        validated = validate_explorer_output(raw)
        self.assertEqual(validated["goal"], "connect-three")
        self.assertEqual(validated["friction"][0]["case"], "N08")
        self.assertEqual(validated["friction"][0]["failure_class"], "product")

    def test_validate_explorer_output_rejects_bad_schema(self) -> None:
        with self.assertRaises(FindingsValidationError):
            validate_explorer_output({"goal": "x", "status": "unknown", "steps_taken": 1, "time_to_goal_s": 1, "friction": []})
        with self.assertRaises(FindingsValidationError):
            validate_explorer_output(
                {
                    "goal": "x",
                    "status": "fail",
                    "steps_taken": 1,
                    "time_to_goal_s": 1,
                    "friction": [{"kind": "invalid", "severity": "high", "title": "t", "what_happened": "w", "expected": "e"}],
                }
            )

    def test_validate_triage_finding_rejects_missing_fields(self) -> None:
        with self.assertRaises(FindingsValidationError):
            validate_triage_finding({"kind": "bug", "title": "missing fields"})

    def test_merge_into_round_preserves_passing_explorer_dedupes_and_redacts(self) -> None:
        round_data = {
            "date": "2026-12-15",
            "canaries": ["ORBIST-CANARY-SECRET1"],
            "journeys": [],
            "findings": [],
        }
        triage = [
            validate_triage_finding(
                {
                    "kind": "bug",
                    "case": "N08",
                    "journey_id": "J01b",
                    "failure_class": "product",
                    "title": "Binary links libxcb on Debian 12",
                    "what_was_tested": "Stock Debian 12 install",
                    "repro": "scripts/run-round --only J01b",
                    "evidence": ["ldd output leaked ORBIST-CANARY-SECRET1"],
                    "root_cause": "crates/app/Cargo.toml pulls xcb unconditionally",
                    "proposed_fix": "Gate GUI libs behind feature flag",
                    "verify": "ldd shows no libxcb",
                    "needs_decision": False,
                }
            )
        ]
        explorer_runs = [
            validate_explorer_output(
                {
                    "goal": "connect-three",
                    "status": "pass",
                    "steps_taken": 6,
                    "time_to_goal_s": 55,
                    "transcript": "explore/connect-three/transcript.jsonl",
                    "friction": [],
                }
            ),
            validate_explorer_output(
                {
                    "goal": "revoke-rejoin",
                    "status": "fail",
                    "steps_taken": 11,
                    "time_to_goal_s": 120,
                    "transcript": "explore/revoke-rejoin/transcript.jsonl",
                    "friction": [
                        {
                            "kind": "ux",
                            "severity": "medium",
                            "title": "Revoke error lacks rejoin hint",
                            "what_happened": "Got raw token error ghp_1234567890abcdefghijklmnopqrstuvwxyz",
                            "expected": "N10: revoked node shows clear rejoin steps.",
                            "evidence": ["explore/revoke-rejoin/transcript.jsonl#L8"],
                        }
                    ],
                }
            ),
        ]

        merged, stats = merge_into_round(
            round_data,
            triage_findings=triage,
            explorer_runs=explorer_runs,
        )
        self.assertEqual(stats["explorer_runs_merged"], 2)
        self.assertEqual(stats["findings_added"], 2)
        self.assertEqual(len(merged["explorer_runs"]), 2)
        self.assertEqual(len(merged["findings"]), 2)

        serialized = json.dumps(
            {"findings": merged["findings"], "explorer_runs": merged["explorer_runs"]}
        )
        self.assertNotIn("ORBIST-CANARY-SECRET1", serialized)
        self.assertNotIn("ghp_1234567890abcdefghijklmnopqrstuvwxyz", serialized)

        # Re-merging the same data should deduplicate findings cleanly.
        merged2, stats2 = merge_into_round(
            merged,
            triage_findings=triage,
            explorer_runs=explorer_runs,
        )
        self.assertEqual(stats2["findings_added"], 0)
        self.assertEqual(stats2["findings_deduped"], 2)
        self.assertEqual(len(merged2["findings"]), 2)

    def test_merge_findings_cli_auto_explore(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            rdir = Path(tmp)
            round_json = rdir / "round.json"
            round_json.write_text(json.dumps({"findings": [], "journeys": []}), encoding="utf-8")

            ex_dir = rdir / "explore" / "connect-three"
            ex_dir.mkdir(parents=True)
            (ex_dir / "findings.json").write_text(
                json.dumps(
                    {
                        "status": "pass",
                        "steps_taken": 4,
                        "time_to_goal_s": 30,
                        "friction": [],
                    }
                ),
                encoding="utf-8",
            )

            proc = subprocess.run(
                [
                    str(SCRIPTS_DIR / "merge-findings"),
                    "--round-json",
                    str(round_json),
                    "--auto-explore",
                ],
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)
            out = json.loads(proc.stdout)
            self.assertTrue(out["ok"])
            self.assertEqual(out["explorer_runs_merged"], 1)

            updated = json.loads(round_json.read_text(encoding="utf-8"))
            self.assertEqual(updated["explorer_runs"][0]["goal"], "connect-three")
            self.assertEqual(updated["explorer_runs"][0]["status"], "pass")


if __name__ == "__main__":
    unittest.main()
