"""Unit tests for scripts/autopilot phase transitions, coordinator rendering, and report issue map."""

from __future__ import annotations

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

TESTS_DIR = Path(__file__).resolve().parent
SKILL_DIR = TESTS_DIR.parent
SCRIPTS_DIR = SKILL_DIR / "scripts"
FIXTURE_DIR = TESTS_DIR / "fixtures" / "round_20261215T122105Z"

sys.path.insert(0, str(SCRIPTS_DIR))

from lib.autopilot import DEFAULT_EXPLORE_GOALS, plan_next_actions  # noqa: E402
from lib.reporting import (  # noqa: E402
    build_pr_summary_comment,
    build_round_body,
    format_coordinator,
)


def _write_dummy_explore_findings(round_dir: Path, goal: str) -> None:
    ws = round_dir / "explore" / goal
    ws.mkdir(parents=True, exist_ok=True)
    (ws / "findings.json").write_text(
        json.dumps(
            {
                "goal": goal,
                "status": "pass",
                "steps_taken": 3,
                "time_to_goal_s": 10,
                "transcript": f"explore/{goal}/transcript.jsonl",
                "screenshots": [],
                "friction": [],
            },
            indent=2,
        ),
        encoding="utf-8",
    )


def _build_filed_issues_from_report_out(report_out: dict) -> dict:
    return {
        "repo": report_out["repo"],
        "parent_issue_number": report_out["parent_issue_number"],
        "round_issue_number": report_out["round_issue_number"],
        "issues": [
            {
                "number": int(str(item["issue_ref"]).lstrip("#")),
                "issue_ref": item["issue_ref"],
                "kind": item["kind"],
                "title": item["title"],
                "action": item["action"],
            }
            for item in report_out["findings"]
        ],
    }


class AutopilotTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.round_dir = Path(self._tmp.name) / "20261215T122105Z"
        self.round_dir.mkdir(parents=True)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def _copy_pre_merge(self) -> None:
        shutil.copy2(FIXTURE_DIR / "round.pre-merge.json", self.round_dir / "round.json")

    def _copy_merged(self) -> None:
        shutil.copy2(FIXTURE_DIR / "round.json", self.round_dir / "round.json")

    def _copy_triage(self) -> None:
        shutil.copytree(FIXTURE_DIR / "triage", self.round_dir / "triage", dirs_exist_ok=True)

    def _copy_connect_three_explore(self) -> None:
        dst = self.round_dir / "explore" / "connect-three"
        dst.mkdir(parents=True, exist_ok=True)
        shutil.copy2(
            FIXTURE_DIR / "explore" / "connect-three" / "findings.json",
            dst / "findings.json",
        )

    def _complete_all_explore_outputs(self) -> None:
        self._copy_connect_three_explore()
        for goal in DEFAULT_EXPLORE_GOALS:
            if goal != "connect-three":
                _write_dummy_explore_findings(self.round_dir, goal)

    def _attach_all_explorer_runs_to_round(self) -> None:
        rpath = self.round_dir / "round.json"
        data = json.loads(rpath.read_text(encoding="utf-8"))
        existing_goals = {r.get("goal") for r in data.get("explorer_runs", [])}
        for goal in DEFAULT_EXPLORE_GOALS:
            if goal not in existing_goals:
                data.setdefault("explorer_runs", []).append(
                    {
                        "goal": goal,
                        "status": "pass",
                        "steps_taken": 3,
                        "time_to_goal_s": 10,
                        "transcript": f"explore/{goal}/transcript.jsonl",
                        "screenshots": [],
                        "friction": [],
                    }
                )
        rpath.write_text(json.dumps(data, indent=2), encoding="utf-8")

    def test_phase1_triage_and_explore_and_idempotency(self) -> None:
        self._copy_pre_merge()

        # Initial run (default batched): 1 triage spawn for 9 fingerprints + 4 preps + 1 explorer spawn for 4 goals
        plan = plan_next_actions(
            self.round_dir,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        self.assertEqual(plan["phase"], "triage+explore")
        triage_actions = [a for a in plan["actions"] if a.get("role") == "triage"]
        explore_spawns = [a for a in plan["actions"] if a.get("role") == "explorer"]
        explore_preps = [
            a for a in plan["actions"] if a["kind"] == "run" and a["name"].startswith("explore-prep-")
        ]

        # Batched: 1 triage spawn covering all 9 unique fingerprints, 4 preps, 1 explorer spawn
        self.assertEqual(len(triage_actions), 1)
        self.assertEqual(len(explore_spawns), 1)
        self.assertEqual(len(explore_preps), 4)

        triage_batch = triage_actions[0]
        self.assertEqual(triage_batch["kind"], "spawn")
        self.assertEqual(triage_batch["name"], "triage-batch")
        self.assertEqual(len(triage_batch["fingerprints"]), 9)
        self.assertEqual(len(triage_batch["out_jsons"]), 9)
        self.assertEqual(triage_batch["depends_on"], [])
        self.assertIn("=====", triage_batch["prompt"])
        self.assertIn("shared root causes ONCE", triage_batch["prompt"])
        for token in ("<ROUND_DIR>", "<JOURNEY_ID>", "<FINGERPRINT>", "<SOURCE_DIR>", "<OUT_JSON>"):
            self.assertNotIn(token, triage_batch["prompt"])
        for jid in triage_batch["journey_ids"]:
            self.assertIn(jid, triage_batch["prompt"])

        # Explore-prep actions must precede the batched explorer spawn
        prep_indices = [
            idx for idx, a in enumerate(plan["actions"]) if a["kind"] == "run" and a["name"].startswith("explore-prep-")
        ]
        explorer_idx = next(idx for idx, a in enumerate(plan["actions"]) if a.get("role") == "explorer")
        self.assertTrue(all(i < explorer_idx for i in prep_indices))

        explore_batch = explore_spawns[0]
        self.assertEqual(explore_batch["kind"], "spawn")
        self.assertEqual(explore_batch["name"], "explore-batch")
        self.assertEqual(explore_batch["goals"], list(DEFAULT_EXPLORE_GOALS))
        self.assertEqual(
            explore_batch["depends_on"],
            [f"explore-prep-{g}" for g in DEFAULT_EXPLORE_GOALS],
        )
        self.assertIn("=====", explore_batch["prompt"])
        self.assertIn("SEQUENTIALLY", explore_batch["prompt"])
        self.assertIn("Between goals", explore_batch["prompt"])
        for token in ("<WORKSPACE_DIR>", "<GOAL>", "<HOSTS>"):
            self.assertNotIn(token, explore_batch["prompt"])

        # After copying all triage outputs + connect-three findings + prepping run-remote-task brief:
        self._copy_triage()
        self._copy_connect_three_explore()
        prepped_ws = self.round_dir / "explore" / "run-remote-task"
        prepped_ws.mkdir(parents=True, exist_ok=True)
        (prepped_ws / "brief.md").write_text("# Brief\n", encoding="utf-8")

        plan2 = plan_next_actions(
            self.round_dir,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        self.assertEqual(plan2["phase"], "explore")
        self.assertEqual([a for a in plan2["actions"] if a.get("role") == "triage"], [])
        spawns2 = [a for a in plan2["actions"] if a.get("role") == "explorer"]
        self.assertEqual(len(spawns2), 1)
        self.assertEqual(
            spawns2[0]["goals"], ["run-remote-task", "offline-visibility", "revoke-rejoin"]
        )
        # run-remote-task already has brief.md -> only the 2 unprepped goals are in depends_on
        self.assertEqual(
            spawns2[0]["depends_on"],
            ["explore-prep-offline-visibility", "explore-prep-revoke-rejoin"],
        )

    def test_phase1_split_emits_per_item_spawns(self) -> None:
        self._copy_pre_merge()

        plan = plan_next_actions(
            self.round_dir,
            split=True,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        self.assertEqual(plan["phase"], "triage+explore")
        triage_actions = [a for a in plan["actions"] if a.get("role") == "triage"]
        explore_spawns = [a for a in plan["actions"] if a.get("role") == "explorer"]
        explore_preps = [
            a for a in plan["actions"] if a["kind"] == "run" and a["name"].startswith("explore-prep-")
        ]

        self.assertEqual(len(triage_actions), 9)
        self.assertEqual(len(explore_spawns), 4)
        self.assertEqual(len(explore_preps), 4)
        self.assertEqual([a["goal"] for a in explore_spawns], list(DEFAULT_EXPLORE_GOALS))
        for act in triage_actions:
            self.assertEqual(act["kind"], "spawn")
            for token in ("<ROUND_DIR>", "<JOURNEY_ID>", "<FINGERPRINT>", "<SOURCE_DIR>", "<OUT_JSON>"):
                self.assertNotIn(token, act["prompt"])
        for act in explore_spawns:
            self.assertEqual(act["depends_on"], [f"explore-prep-{act['goal']}"])
            for token in ("<WORKSPACE_DIR>", "<GOAL>", "<HOSTS>"):
                self.assertNotIn(token, act["prompt"])

    def test_phase2_merge_and_report_transitions(self) -> None:
        self._copy_pre_merge()
        self._copy_triage()
        self._complete_all_explore_outputs()

        # Pre-merge round.json + no filed issues -> both merge-findings and report
        plan = plan_next_actions(
            self.round_dir,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        self.assertEqual(plan["phase"], "merge+report")
        names = [a["name"] for a in plan["actions"]]
        self.assertEqual(names, ["merge-findings", "report"])
        self.assertEqual(plan["actions"][0]["kind"], "run")
        self.assertIn("--auto-explore", plan["actions"][0]["cmd"])
        self.assertEqual(plan["actions"][1]["depends_on"], ["merge-findings"])

        # After merge completes -> only report remains
        self._copy_merged()
        self._attach_all_explorer_runs_to_round()
        plan2 = plan_next_actions(
            self.round_dir,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        self.assertEqual(plan2["phase"], "merge+report")
        self.assertEqual([a["name"] for a in plan2["actions"]], ["report"])
        self.assertEqual(plan2["actions"][0]["depends_on"], [])

    def test_phase3_fix_and_journey_repair_with_filed_issues_and_cap(self) -> None:
        self._copy_merged()
        self._copy_triage()
        self._complete_all_explore_outputs()
        self._attach_all_explorer_runs_to_round()

        report_out = json.loads((FIXTURE_DIR / "report-out.json").read_text(encoding="utf-8"))
        rpath = self.round_dir / "round.json"
        data = json.loads(rpath.read_text(encoding="utf-8"))
        data["filed_issues"] = _build_filed_issues_from_report_out(report_out)
        rpath.write_text(json.dumps(data, indent=2), encoding="utf-8")

        # Pure harness findings, including proposed journey repairs, cannot trigger fixes.
        for finding in data["findings"]:
            if finding.get("journey_id") == "J01":
                finding["harness_induced"] = True
            if finding.get("journey_id") == "J02":
                finding["failure_class"] = "environment"
        rpath.write_text(json.dumps(data))
        skipped = plan_next_actions(self.round_dir, gh_issues_fn=lambda _: [], gh_prs_fn=lambda _: [])
        self.assertFalse([a for a in skipped["actions"] if a["kind"] == "spawn"])

        # Keep cap coverage with eligible product changes requiring journey updates.
        for finding in data["findings"]:
            finding.pop("harness_induced", None)
            if finding.get("journey_fix"):
                finding["failure_class"] = "product"
        rpath.write_text(json.dumps(data))

        # No open PRs -> 1 product bug (#22) + 1 journey-repair (J02) = max 2 implementers
        plan = plan_next_actions(
            self.round_dir,
            tested_branch="datamonsterr/build-everything",
            gh_issues_fn=lambda _: [{"number": 22, "state": "OPEN"}],
            gh_prs_fn=lambda _repo: [],
        )
        self.assertEqual(plan["phase"], "fix")
        self.assertEqual(len(plan["actions"]), 2)
        self.assertEqual(plan["actions"][0]["role"], "fix")
        self.assertEqual(plan["actions"][0]["issue_number"], 22)
        self.assertIn("Fix GitHub issue #22", plan["actions"][0]["prompt"])
        self.assertIn("datamonsterr/build-everything", plan["actions"][0]["prompt"])
        self.assertIn("Fixes #22", plan["actions"][0]["prompt"])
        self.assertEqual(plan["actions"][1]["role"], "journey-repair")
        self.assertEqual(plan["actions"][1]["journey_id"], "J02")
        self.assertEqual(plan["actions"][1]["file"], "journeys/J02-enrollment-pairing.json")
        # needs_decision UX finding is surfaced for human review
        self.assertEqual(len(plan.get("needs_decision", [])), 1)

        # Open PR #19 (related_pr for #22) skips duplicate fix and fills 2 journey-repair slots
        open_prs = [
            {
                "number": 19,
                "title": "Fix orbist --version",
                "body": "Fixes #22",
                "state": "OPEN",
                "baseRefName": "datamonsterr/build-everything",
                "headRefName": "fix/22-version",
            }
        ]
        plan2 = plan_next_actions(
            self.round_dir,
            tested_branch="datamonsterr/build-everything",
            gh_issues_fn=lambda _: [{"number": 22, "state": "OPEN"}],
            gh_prs_fn=lambda _repo: open_prs,
        )
        self.assertEqual(plan2["phase"], "fix")
        self.assertEqual([a["role"] for a in plan2["actions"]], ["journey-repair", "journey-repair"])
        self.assertEqual(plan2["waiting_on_prs"], ["#19"])

    def test_fix_refreshes_closed_and_duplicate_issues(self):
        data = {"branch": "main", "tier": "containers",
                "filed_issues": {"round_issue_number": 54, "issues": [
                    {"number": n, "state": "OPEN"} for n in (55, 56, 57)]},
                "findings": [{"kind": "bug", "duplicate_of": n, "journey_id": "J01"}
                             for n in (55, 56, 57)]}
        (self.round_dir / "round.json").write_text(json.dumps(data))
        issues = [{"number": 55, "state": "OPEN"}, {"number": 56, "state": "CLOSED", "stateReason": "DUPLICATE"},
                  {"number": 57, "state": "closed"}]
        plan = plan_next_actions(self.round_dir, goals=[], repo="owner/repo",
                                 gh_issues_fn=lambda _: issues, gh_prs_fn=lambda _: [])
        self.assertEqual([a["name"] for a in plan["actions"]], ["fix-issue-55"])

    def test_phase3_gh_issue_list_fallback_when_no_issue_map(self) -> None:
        self._copy_merged()
        self._copy_triage()
        self._complete_all_explore_outputs()
        self._attach_all_explorer_runs_to_round()

        report_out = json.loads((FIXTURE_DIR / "report-out.json").read_text(encoding="utf-8"))
        gh_issues = [
            {
                "number": 21,
                "title": "[round] 2026-12-15 @ 0862484 (containers) [20261215T122105Z]",
                "body": "Round summary",
                "state": "OPEN",
                "labels": [{"name": "multidevice-test"}],
            },
            *[
                {
                    "number": int(str(item["issue_ref"]).lstrip("#")),
                    "title": item["title"],
                    "body": "",
                    "state": "OPEN",
                    "labels": [{"name": "multidevice-test"}],
                }
                for item in report_out["findings"]
            ],
        ]

        plan = plan_next_actions(
            self.round_dir,
            gh_issues_fn=lambda _repo: gh_issues,
            gh_prs_fn=lambda _repo: [],
        )
        self.assertEqual(plan["phase"], "fix")
        self.assertEqual(plan["actions"][0]["role"], "fix")
        self.assertEqual(plan["actions"][0]["issue_number"], 22)

    def test_verify_groups_issues_and_journeys_per_open_fix_head(self) -> None:
        data = {
            "branch": "feature", "tier": "containers",
            "filed_issues": {"round_issue_number": 21, "issues": [{"number": 22}, {"number": 23}]},
            "findings": [
                {"kind": "bug", "duplicate_of": number, "journey_id": jid}
                for number, jid in [(22, "J02"), (22, "J01"), (23, "J03"), (23, "J02")]
            ],
        }
        pr = {"number": 19, "headRefOid": "abc", "state": "OPEN", "baseRefName": "feature",
              "body": "Fixes #23, fixes #22. Fixes #99"}
        prs = [pr, dict(pr, number=20, body="Fixes #22"),
               dict(pr, number=24, baseRefName="other"),
               dict(pr, number=25, title="Fixes #23", body=""),
               dict(pr, number=26, state="CLOSED"), dict(pr, number=27, body="Fixes #222")]

        def plan():
            (self.round_dir / "round.json").write_text(json.dumps(data))
            return plan_next_actions(self.round_dir, goals=[], repo="owner/repo", gh_issues_fn=lambda _: [], gh_prs_fn=lambda _: prs)

        result = plan()
        self.assertEqual(result, plan())
        self.assertEqual(result["phase"], "verify-fix")
        first, report, second, report2 = result["actions"]
        slugs = set()
        for run, publish, number, only in [(first, report, "19", "J01,J02,J03"),
                                            (second, report2, "20", "J01,J02")]:
            self.assertEqual(run["kind"], "run")
            self.assertEqual(run["depends_on"], [] if run is first else [report["name"]])
            cmd = run["cmd"]
            self.assertEqual(cmd[:9], [str(SCRIPTS_DIR / "run-round"), "--artifacts", "ci", "--pr", number,
                                      "--rerun-failed", str(self.round_dir), "--only", only])
            slug = cmd[cmd.index("--round-id") + 1]
            self.assertRegex(slug, r"^[a-z0-9-]+$")
            slugs.add(slug)
            self.assertEqual(publish["kind"], "run")
            self.assertEqual(publish["depends_on"], [run["name"]])
            self.assertEqual(publish["cmd"], [str(SCRIPTS_DIR / "report"), "--verify-fix", number,
                             "--round-json", str(SKILL_DIR / "state" / "rounds" / slug / "round.json")])
        self.assertEqual(len(slugs), 2)
        with mock.patch.dict("os.environ", ORBIST_MDT_STATE_DIR=str(self.round_dir)):
            output = Path(plan()["actions"][1]["cmd"][-1])
            output.parent.mkdir(parents=True)
            output.write_text("{}")
            retry = plan()["actions"]
            self.assertEqual(retry[0]["name"], report["name"])
            self.assertEqual(retry[0]["depends_on"], [])
        data["verified_fixes"] = {
            "19": {"sha": "abc", "issues": [23, 22], "passed": True},
            "20": {"sha": "abc", "issues": [22], "passed": False},
        }
        waiting = plan()
        self.assertEqual(waiting["phase"], "waiting")
        self.assertEqual(waiting["reasons"], ["PR #19 awaiting review", "PR #20 awaiting review", "PR #25 awaiting review"])
        self.assertEqual(waiting["actions"], [])
        pr["headRefOid"] = "def"
        rerun, publish = plan()["actions"]
        self.assertNotEqual(rerun["cmd"], first["cmd"])
        self.assertNotEqual(publish["cmd"], report["cmd"])
        pr["headRefOid"] = "abc"
        data["verified_fixes"]["19"]["issues"] = [22]
        self.assertEqual(plan()["phase"], "verify-fix")

    def test_rerun_then_wait_for_decision_then_done(self) -> None:
        self._copy_merged()
        self._copy_triage()
        self._complete_all_explore_outputs()
        self._attach_all_explorer_runs_to_round()

        report_out = json.loads((FIXTURE_DIR / "report-out.json").read_text(encoding="utf-8"))
        rpath = self.round_dir / "round.json"
        data = json.loads(rpath.read_text(encoding="utf-8"))
        data["filed_issues"] = _build_filed_issues_from_report_out(report_out)
        data["repaired_journeys"] = ["J02", "J03", "J04", "J06", "J07", "J08", "J09", "J10"]
        rpath.write_text(json.dumps(data, indent=2), encoding="utf-8")

        merged_prs = [
            {
                "number": 19,
                "title": "Fix orbist --version",
                "body": "Fixes #22",
                "state": "MERGED",
                "baseRefName": "datamonsterr/build-everything",
                "headRefName": "fix/22-version",
            }
        ]
        plan = plan_next_actions(
            self.round_dir,
            tested_branch="datamonsterr/build-everything",
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: merged_prs,
        )
        data["repaired_journeys"].remove("J02")
        rpath.write_text(json.dumps(data))
        merged_repair = dict(merged_prs[0], number=30, body="journey-repair J02")
        open_fix = dict(merged_prs[0], state="OPEN", number=20, headRefOid="abc")
        verify = plan_next_actions(
            self.round_dir,
            tested_branch="datamonsterr/build-everything",
            gh_issues_fn=lambda _: [],
            gh_prs_fn=lambda _: [merged_repair, open_fix],
        )
        self.assertEqual(verify["phase"], "verify-fix")
        self.assertEqual(verify["merged_fix_prs"], ["#30"])
        data["repaired_journeys"].append("J02")
        run, report = verify["actions"]
        self.assertEqual(run["cmd"][run["cmd"].index("--only") + 1], "J01")
        self.assertEqual(report["depends_on"], [run["name"]])

        self.assertEqual(plan["phase"], "rerun")
        self.assertEqual(len(plan["actions"]), 1)
        self.assertEqual(plan["actions"][0]["kind"], "run")
        self.assertIn("--rerun-failed", plan["actions"][0]["cmd"])
        self.assertIn("datamonsterr/build-everything", plan["actions"][0]["cmd"])

        # Rerun completion still leaves a UX decision outstanding.
        data["rerun_completed"] = True
        rpath.write_text(json.dumps(data, indent=2), encoding="utf-8")
        waiting = plan_next_actions(self.round_dir, gh_issues_fn=lambda _: [], gh_prs_fn=lambda _: merged_prs)
        self.assertEqual(waiting["phase"], "waiting")
        self.assertEqual(waiting["actions"], [])
        self.assertEqual(waiting["reasons"], ["needs-decision #23"])
        for finding in data["findings"]:
            finding["needs_decision"] = False
        rpath.write_text(json.dumps(data))
        plan_done = plan_next_actions(
            self.round_dir,
            tested_branch="datamonsterr/build-everything",
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: merged_prs,
        )
        self.assertEqual(plan_done["phase"], "done")
        self.assertEqual(plan_done["actions"], [])

    def test_container_coordinator_rendering_replaces_tophost(self) -> None:
        data = json.loads((FIXTURE_DIR / "round.json").read_text(encoding="utf-8"))
        # Legacy fixture recorded coordinator="tophost" despite tier="containers"
        self.assertEqual(data["tier"], "containers")
        self.assertEqual(data["coordinator"], "tophost")

        self.assertEqual(format_coordinator(data), "c1/c2/c3")

        round_body = build_round_body(data, [], [])
        self.assertIn("**Coordinator**: c1/c2/c3", round_body)
        self.assertNotIn("**Coordinator**: tophost", round_body)

        pr_comment = build_pr_summary_comment(data, "#21", [], [])
        self.assertIn("**Coordinator**: `c1/c2/c3`", pr_comment)
        self.assertNotIn("**Coordinator**: `tophost`", pr_comment)

    def test_autopilot_cli_prints_valid_json(self) -> None:
        self._copy_pre_merge()
        proc = subprocess.run(
            [
                sys.executable,
                str(SCRIPTS_DIR / "autopilot"),
                "--round-dir",
                str(self.round_dir),
                "--tested-branch",
                "datamonsterr/build-everything",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        payload = json.loads(proc.stdout)
        self.assertEqual(payload["phase"], "triage+explore")
        self.assertEqual(len([a for a in payload["actions"] if a.get("role") == "triage"]), 1)
        self.assertEqual(len([a for a in payload["actions"] if a.get("role") == "explorer"]), 1)

        proc_split = subprocess.run(
            [
                sys.executable,
                str(SCRIPTS_DIR / "autopilot"),
                "--round-dir",
                str(self.round_dir),
                "--tested-branch",
                "datamonsterr/build-everything",
                "--split",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc_split.returncode, 0, proc_split.stderr)
        payload_split = json.loads(proc_split.stdout)
        self.assertEqual(len([a for a in payload_split["actions"] if a.get("role") == "triage"]), 9)
        self.assertEqual(len([a for a in payload_split["actions"] if a.get("role") == "explorer"]), 4)

    def test_explorer_tier_hosts_and_final_cleanup_action(self) -> None:
        self._copy_pre_merge()

        # Containers round -> all explorer preps and prompts use c1/c2/c3, and cleanup runs after explore-batch
        plan = plan_next_actions(
            self.round_dir,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        preps = {
            a["name"]: a for a in plan["actions"] if a["kind"] == "run" and a["name"].startswith("explore-prep-")
        }
        self.assertIn("--tier", preps["explore-prep-run-remote-task"]["cmd"])
        self.assertIn("containers", preps["explore-prep-run-remote-task"]["cmd"])
        self.assertIn("c1,c2", preps["explore-prep-run-remote-task"]["cmd"])
        self.assertIn("c1,c2,c3", preps["explore-prep-offline-visibility"]["cmd"])
        self.assertIn("c1,c2,c3", preps["explore-prep-revoke-rejoin"]["cmd"])

        explore_batch = next(a for a in plan["actions"] if a.get("role") == "explorer")
        self.assertEqual(explore_batch["tier"], "containers")
        self.assertIn("Hosts: c1, c2", explore_batch["prompt"])
        self.assertNotIn("Hosts: thinkbook", explore_batch["prompt"])

        cleanup = next(a for a in plan["actions"] if a["name"] == "explore-cleanup")
        self.assertEqual(cleanup["kind"], "run")
        self.assertEqual(cleanup["depends_on"], ["explore-batch"])
        self.assertIn("--cleanup", cleanup["cmd"])
        self.assertIn("containers", cleanup["cmd"])

        # Split mode -> explore-cleanup depends on all 4 explorer spawns
        plan_split = plan_next_actions(
            self.round_dir,
            split=True,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        cleanup_split = next(a for a in plan_split["actions"] if a["name"] == "explore-cleanup")
        self.assertEqual(
            cleanup_split["depends_on"],
            [f"explore-{g}" for g in DEFAULT_EXPLORE_GOALS],
        )

        # Real round -> explorer preps and cleanup target thinkbook/dat-home/tophost
        rpath = self.round_dir / "round.json"
        data = json.loads(rpath.read_text(encoding="utf-8"))
        data["tier"] = "real"
        rpath.write_text(json.dumps(data, indent=2), encoding="utf-8")

        plan_real = plan_next_actions(
            self.round_dir,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        preps_real = {
            a["name"]: a for a in plan_real["actions"] if a["kind"] == "run" and a["name"].startswith("explore-prep-")
        }
        self.assertIn("real", preps_real["explore-prep-run-remote-task"]["cmd"])
        self.assertIn("thinkbook,tophost", preps_real["explore-prep-run-remote-task"]["cmd"])
        self.assertIn("thinkbook,dat-home", preps_real["explore-prep-revoke-rejoin"]["cmd"])
        cleanup_real = next(a for a in plan_real["actions"] if a["name"] == "explore-cleanup")
        self.assertIn("real", cleanup_real["cmd"])

        # After all findings exist, pending .env.json cleanup still emits explore-cleanup before merge+report
        self._copy_triage()
        self._complete_all_explore_outputs()
        env_path = self.round_dir / "explore" / ".env.json"
        env_path.write_text(json.dumps({"tier": "real", "cleanup_done": False}), encoding="utf-8")
        plan_pending_cleanup = plan_next_actions(
            self.round_dir,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        self.assertEqual(plan_pending_cleanup["phase"], "explore")
        self.assertEqual([a["name"] for a in plan_pending_cleanup["actions"]], ["explore-cleanup"])

        env_path.write_text(json.dumps({"tier": "real", "cleanup_done": True}), encoding="utf-8")
        plan_after_cleanup = plan_next_actions(
            self.round_dir,
            gh_issues_fn=lambda _repo: [],
            gh_prs_fn=lambda _repo: [],
        )
        self.assertEqual(plan_after_cleanup["phase"], "merge+report")


if __name__ == "__main__":
    unittest.main()
