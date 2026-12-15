"""Regression cases from the second 2026-12-15 round, with synthetic evidence."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

FIXTURES = Path(__file__).resolve().parent / "fixtures"
sys.path.insert(0, str(FIXTURES.parent.parent / "scripts"))

from lib.autopilot import plan_next_actions
from lib.explore_merge import FindingsValidationError, merge_into_round, validate_explorer_output
from lib.reporting import build_report_plan, list_open_issues


class DedupeTests(unittest.TestCase):
    def setUp(self):
        self.data = json.loads((FIXTURES / "round_20261215T135633Z.json").read_text())
        self.findings = self.data["findings"]

    def test_three_goals_merge_by_title_and_duplicate(self):
        runs = []
        for item in self.findings:
            if item["duplicate_of"] == 27:
                runs.append(validate_explorer_output(dict(
                    goal=item["goal"], status="fail", steps_taken=2, time_to_goal_s=10,
                    friction=[dict(item, severity="high", what_happened="missing", expected="docs")],
                )))
        del runs[0]["friction"][0]["duplicate_of"]
        runs[0]["friction"][0]["title"] = "No CLI pairing example!"
        runs[1]["friction"][0]["title"] = "NO example of CLI pairing"
        runs[2]["friction"][0]["title"] = "No CLI pairing example in the"
        merged, stats = merge_into_round({}, explorer_runs=runs)
        self.assertEqual(stats["findings_deduped"], 2)
        finding, = merged["findings"]
        self.assertEqual(finding["duplicate_of"], 27)
        self.assertEqual(finding["goals"], [r["goal"] for r in runs])
        for run in runs:
            self.assertIn("transcript: " + run["transcript"], finding["evidence"])
        self.assertEqual(merge_into_round(merged, explorer_runs=runs)[0], merged)
        runs[0]["friction"][0]["duplicate_of"] = True
        with self.assertRaises(FindingsValidationError):
            validate_explorer_output(runs[0])

    def test_shared_error_and_root_cause_bridge_different_titles(self):
        run = validate_explorer_output(dict(
            goal="install", status="fail", steps_taken=1, time_to_goal_s=2,
            friction=[dict(kind="bug", severity="high", title="Service unavailable",
                           what_happened="No window", expected="Desktop starts",
                           root_cause_key="Desktop Socket SUN_LEN", harness_induced=True)],
        ))
        triage = [
            dict(title="Launch blocked", fingerprint="one", evidence=["thinkbook stderr: ERROR: Bind   failed\nother"]),
            dict(title="Long home", fingerprint="two", evidence=["error: bind failed\nmore"],
                 root_cause_key="desktop-socket-sun-len"),
            dict(title="Different error", evidence=["error: missing binary"]),
        ]
        merged, _ = merge_into_round({}, triage_findings=triage, explorer_runs=[run])
        first, other = merged["findings"]
        self.assertEqual(first["fingerprints"], ["one", "two"])
        self.assertEqual(first["goals"], ["install"])
        self.assertTrue(first["harness_induced"])
        self.assertEqual(other["title"], "Different error")
        self.assertEqual(merge_into_round(merged, triage_findings=triage, explorer_runs=[run])[0], merged)

    def test_title_only_merges_evidence_refs(self):
        items = [item for item in self.findings if item.pop("duplicate_of") == 27]
        for item in items:
            item["evidence_refs"] = [item["goal"], "common"]
        merged, _ = merge_into_round({"findings": items})
        finding, = merged["findings"]
        self.assertEqual(finding["evidence_refs"], [
            "offline-visibility", "common", "revoke-rejoin", "run-remote-task",
        ])

    def test_prior_issues_receive_evidence_and_round_links(self):
        prior = json.loads((FIXTURES / "round_20261215T122105Z/report-out.json").read_text())
        issues = [dict(i, number=int(i["issue_ref"][1:])) for i in prior["findings"]]
        merged, _ = merge_into_round(self.data)
        plan = build_report_plan(merged, repo="owner/repo", existing_open_issues=issues)
        self.assertEqual([a["issue_ref"] for a in plan["findings"]], ["#22", "#24", "#27", "#26"])
        for action in plan["findings"]:
            self.assertEqual(action["action"], "comment_existing")
            self.assertIn(action["issue_ref"], plan["round_issue"]["create_payload"]["body"])
            self.assertIn("Still reproduces in Round", action["payload"]["body"])
        for i in (5, 8, 12):
            self.assertIn(f"excerpt {i}", plan["findings"][2]["payload"]["body"])

    def test_fuzzy_title_without_duplicate_hint(self):
        del self.findings[1]["duplicate_of"]
        plan = build_report_plan(
            {"findings": [self.findings[1]]}, repo="owner/repo",
            existing_open_issues=[{"number": 24, "title": "[UX] Headless binary names differ from the CLI reference!"}],
        )
        self.assertEqual(plan["findings"][0]["issue_ref"], "#24")

    @patch("lib.reporting.subprocess.run")
    def test_only_parent_tree_in_both_prompts(self, run):
        parent = {"number": 15, "title": "Manual multi-device test"}
        prior = {"number": 21, "title": "Round 1", "parent": parent}
        issue = dict(number=27, title="[UX] No CLI pairing example", parent=prior,
                     body="private log <!-- multidevice-test-fingerprint: abc123 -->")
        run.return_value.stdout = json.dumps([parent, prior, issue, dict(issue, number=99, parent=None)])
        issues = list_open_issues("owner/repo")
        self.assertIn("open", run.call_args.args[0])
        self.assertIn("multidevice-test", run.call_args.args[0])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            (path / "round.json").write_text(json.dumps({"journeys": [
                {"id": "J01", "status": "fail", "steps": [{"status": "fail", "fingerprint": "bad"}]}
            ]}))
            plan = plan_next_actions(path, repo="owner/repo", gh_issues_fn=lambda _: issues)
        prompts = {a["role"]: a["prompt"] for a in plan["actions"] if "prompt" in a}
        self.assertEqual(set(prompts), {"triage", "explorer"})
        for prompt in prompts.values():
            self.assertIn("duplicate_of", prompt)
            self.assertIn('[27, "No CLI pairing example", "UX", "abc123"]', prompt)
            self.assertNotIn("[99,", prompt)
            self.assertNotIn("private log", prompt)

    @patch("lib.reporting.subprocess.run")
    def test_open_finding_under_closed_round(self, run):
        issue = {"title": "[UX] No CLI pairing example", "number": 27,
                 "parent": {"number": 21, "title": "Round 1"}}
        run.side_effect = [
            subprocess.CompletedProcess([], 0, json.dumps([issue])),
            subprocess.CompletedProcess([], 0, json.dumps({"parent": {"title": "Manual multi-device test"}})),
        ]
        self.assertEqual(list_open_issues("owner/repo"), [issue])

    def test_open_fix_in_title_or_body(self):
        finding = self.findings[0]
        self.data.update(findings=[finding], filed_issues={
            "round_issue_number": 31, "issues": [{"number": 22, "title": "Version exits 1"}],
        })
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            for field in ("title", "body"):
                if field == "body":
                    finding["body"] = finding.pop("title")
                    finding["title"] = "Version exits 1"
                (path / "round.json").write_text(json.dumps(self.data))
                def plan(state):
                    return plan_next_actions(path, goals=[], repo="owner/repo",
                                             gh_issues_fn=lambda _: [{"number": 22, "state": "OPEN"}],
                                             gh_prs_fn=lambda _: [{"number": 19, "state": state}])
                self.assertEqual(plan("OPEN")["waiting_on_prs"], ["#19"])
                self.assertEqual(plan("OPEN")["actions"], [])
                self.assertEqual(plan("CLOSED")["actions"][0]["issue_number"], 22)
            finding["body"] = "Tested on PR #19"
            (path / "round.json").write_text(json.dumps(self.data))
            self.assertEqual(plan("OPEN")["actions"][0]["issue_number"], 22)
