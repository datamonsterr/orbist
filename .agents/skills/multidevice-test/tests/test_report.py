"""Unit tests for report payload building, dedupe, sub-issue linking, and redaction."""

from __future__ import annotations

import base64
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SKILL_DIR = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SKILL_DIR / "scripts"))

from lib import evidence  # noqa: E402
from lib.redaction import REDACTED, redact_text  # noqa: E402
from lib.reporting import (  # noqa: E402
    PARENT_ISSUE_TITLE,
    build_pr_summary_comment,
    build_report_plan,
    build_round_body,
    build_round_title,
    build_verify_fix_plan,
    compute_fingerprint,
    detect_open_pr,
    evaluate_verify_fix_pass,
    execute_verify_fix,
    extract_fingerprint,
    find_fix_prs,
    match_fix_pr_issues,
    pr_comment_marker,
    update_round_issue,
    verify_fix_comment_marker,
)

FIXTURE_PATH = Path(__file__).resolve().parent / "fixtures" / "sample_round.json"


class ReportTests(unittest.TestCase):
    def setUp(self) -> None:
        self.round_data = json.loads(FIXTURE_PATH.read_text(encoding="utf-8"))

    def test_redaction_scrubs_canaries_and_secret_patterns(self) -> None:
        raw = (
            "canary=ORBIST-CANARY-20261215 "
            "gh=ghp_1234567890abcdefghij1234567890 "
            "ts=tskey-auth-k1234567890-abcdef "
            "bearer=Bearer eyJhbGciOiJIUzI1NiJ9.secret "
            "custom=MY_CUSTOM_CANARY_99"
        )
        cleaned = redact_text(raw, canaries=["MY_CUSTOM_CANARY_99"])
        for leaked in (
            "ORBIST-CANARY-20261215",
            "ghp_1234567890abcdefghij1234567890",
            "tskey-auth-k1234567890-abcdef",
            "eyJhbGciOiJIUzI1NiJ9.secret",
            "MY_CUSTOM_CANARY_99",
        ):
            self.assertNotIn(leaked, cleaned)
        self.assertIn(REDACTED, cleaned)

    def test_report_plan_builds_sub_issues_labels_and_pr_comment(self) -> None:
        plan = build_report_plan(self.round_data, repo="datamonsterr/orbist")
        self.assertEqual(plan["parent_issue"]["action"], "create")
        self.assertEqual(plan["parent_issue"]["payload"]["title"], PARENT_ISSUE_TITLE)

        # Round issue links to parent via REST sub_issues with sub_issue_id
        self.assertIn("/sub_issues", plan["round_issue"]["link_to_parent_endpoint"])
        self.assertIn("sub_issue_id", plan["round_issue"]["link_to_parent_payload"])
        self.assertIn("PR #42", plan["round_issue"]["create_payload"]["title"])

        # Two findings: 1 bug, 1 ux with needs-decision
        self.assertEqual(len(plan["findings"]), 2)
        bug_plan, ux_plan = plan["findings"]
        self.assertEqual(bug_plan["action"], "create_sub_issue")
        self.assertIn("bug", bug_plan["create_payload"]["labels"])
        self.assertIn("n02", bug_plan["create_payload"]["labels"])
        self.assertIn("ux", ux_plan["create_payload"]["labels"])
        self.assertIn("needs-decision", ux_plan["create_payload"]["labels"])

        # Fingerprint HTML comment is present and extractable
        fp = extract_fingerprint(bug_plan["create_payload"]["body"])
        self.assertEqual(fp, bug_plan["fingerprint"])

        # Secrets/canaries redacted from payloads
        serialized = json.dumps(plan)
        self.assertNotIn("ORBIST-CANARY-20261215", serialized)
        self.assertNotIn("supersecretbearertoken123456", serialized)

        # Single PR summary comment
        self.assertIsNotNone(plan["pr_comment"])
        self.assertEqual(plan["pr_comment"]["pr_number"], 42)

    def test_infra_findings_and_journeys_do_not_create_issues(self) -> None:
        bug = self.round_data["findings"][0]
        bug["failure_class"] = "infra"
        self.round_data["journeys"][-1]["status"] = "infra_error"
        plan = build_report_plan(self.round_data, repo="datamonsterr/orbist")
        self.assertEqual(plan["findings"], [])

    def test_explicit_product_finding_survives_infra_journey(self) -> None:
        bug = self.round_data["findings"][0]
        self.round_data["journeys"] = [{"id": bug["journey_id"], "failure_class": "infra"}]
        product = dict(bug, failure_class="product", title="GLIBC loader error on install")
        self.round_data["findings"] = [bug, product]
        plan = build_report_plan(self.round_data, repo="datamonsterr/orbist")
        self.assertEqual(len(plan["findings"]), 1)
        self.assertEqual(plan["findings"][0]["fingerprint"], compute_fingerprint(product))

    def test_setup_failure_does_not_hide_product_failure_in_another_tier(self) -> None:
        bug = self.round_data["findings"][0]
        self.round_data["journeys"].append(
            {"id": bug["journey_id"], "tier": "real", "failure_class": "infra"}
        )
        self.round_data["findings"].append(dict(bug, tier="real"))
        plan = build_report_plan(self.round_data, repo="datamonsterr/orbist")
        self.assertEqual(len(plan["findings"]), 2)
        self.assertEqual(plan["findings"][0]["fingerprint"], compute_fingerprint(bug))

    def test_dedupe_matches_existing_open_issue_fingerprint(self) -> None:
        first_finding = self.round_data["findings"][0]
        fp = compute_fingerprint(first_finding)
        existing_issues = [
            {
                "number": 10,
                "id": 100010,
                "title": PARENT_ISSUE_TITLE,
                "body": "Parent",
            },
            {
                "number": 77,
                "id": 100077,
                "title": "[N02] Worker stalls",
                "body": f"Prior body\n<!-- multidevice-test-fingerprint: {fp} -->",
            },
        ]
        plan = build_report_plan(
            self.round_data,
            repo="datamonsterr/orbist",
            existing_open_issues=existing_issues,
        )
        self.assertEqual(plan["parent_issue"]["action"], "reuse_existing")
        self.assertEqual(plan["parent_issue"]["issue_number"], 10)

        first_plan = plan["findings"][0]
        self.assertEqual(first_plan["action"], "comment_existing")
        self.assertEqual(first_plan["existing_issue_number"], 77)
        self.assertIn("Still reproduces in Round 2026-12-15", first_plan["payload"]["body"])

        # Second finding is still a new sub-issue
        self.assertEqual(plan["findings"][1]["action"], "create_sub_issue")

    def test_unique_round_title_from_round_id(self) -> None:
        self.assertEqual(
            build_round_title(
                {
                    "round_id": "20261215T122105Z",
                    "date": "2026-12-15",
                    "sha": "08624842a4cc",
                    "pr_number": 7,
                    "branch": "datamonsterr/build-everything",
                    "partial": True,
                }
            ),
            "Round 2026-12-15 12:21Z @ 0862484 (PR #7) [partial]",
        )
        self.assertEqual(
            build_round_title(
                {
                    "round_id": "20261215T122105Z",
                    "sha": "08624842a4cc",
                    "pr_number": None,
                    "branch": "topic/x",
                    "partial": False,
                }
            ),
            "Round 2026-12-15 12:21Z @ 0862484 (topic/x)",
        )

    def test_triage_infra_reclassification_and_rotation_grouping(self) -> None:
        data = {
            "round_id": "20261215T122105Z",
            "date": "2026-12-15",
            "sha": "08624842a4cc",
            "branch": "datamonsterr/build-everything",
            "tier": "containers",
            "coordinator": "tophost",
            "partial": True,
            "overall_result": "fail",
            "journeys": [
                # J01: product failure across 3 identical rotations -> grouped into 1 block in Failed
                *[
                    {
                        "id": "J01",
                        "title": "Install",
                        "spec_cases": ["N08"],
                        "tier": "containers",
                        "coordinator": c,
                        "status": "fail",
                        "summary": "orbist --version failed",
                        "steps": [
                            {"step_id": "install", "host": c, "action": "install", "status": "pass", "reason": "ok"},
                            {
                                "step_id": "verify",
                                "host": c,
                                "action": "exec",
                                "status": "fail",
                                "reason": "hosts/exec failed (exit 1): usage error",
                            },
                        ],
                    }
                    for c in ("c1", "c2", "c3")
                ],
                # J02: triaged as infra across 3 rotations + separate UX finding -> Blocked / infra (harness)
                *[
                    {
                        "id": "J02",
                        "title": "Enrollment",
                        "spec_cases": ["N02"],
                        "tier": "containers",
                        "coordinator": c,
                        "status": "fail",
                        "summary": f"missing --pin for {c}",
                        "steps": [
                            {
                                "step_id": "offer",
                                "host": c,
                                "action": "exec",
                                "status": "fail",
                                "reason": f"hosts/exec failed (exit 1): missing --pin for {c}",
                            }
                        ],
                    }
                    for c in ("c1", "c2", "c3")
                ],
            ],
            "findings": [
                {
                    "source": "triage",
                    "kind": "bug",
                    "failure_class": "product",
                    "journey_id": "J01",
                    "case": "N08",
                    "fingerprint": "J01|verify|hosts/exec failed (exit 1): usage error",
                    "title": "Desktop binary --version exits 1",
                },
                {
                    "source": "triage",
                    "kind": "bug",
                    "failure_class": "infra",
                    "journey_id": "J02",
                    "case": "N02",
                    "fingerprint": "J02|offer|hosts/exec failed (exit 1): missing --pin for <host>",
                    "title": "J02 omits --pin",
                    "root_cause": "Harness forgot --pin",
                    "journey_fix": {
                        "file": "journeys/J02.json",
                        "issues": ["Missing --pin flag"],
                        "corrected_steps": ["1. Run remote-key", "2. Pass --pin"],
                    },
                },
                {
                    "source": "triage",
                    "kind": "ux",
                    "failure_class": "product",
                    "journey_id": "J02",
                    "case": "N02",
                    "fingerprint": "UX|N02|manual-pin",
                    "title": "Enrollment requires manual pin exchange",
                },
            ],
        }
        actions = [
            {"journey_id": "J01", "issue_ref": "#22", "title": "[N08] Desktop binary --version exits 1"},
            {"journey_id": "J02", "issue_ref": "#23", "title": "[N02] Enrollment requires manual pin exchange"},
        ]
        body = build_round_body(data, [], actions)
        failed_sec, rest = body.split("### Blocked / infra (harness)")
        infra_sec, passed_sec = rest.split("### Passed")

        # J01 appears once in Failed with grouped rotations; J02 is NOT in Failed.
        self.assertEqual(failed_sec.count("#### J01 "), 1)
        self.assertIn("**Rotations**: c1: fail · c2: fail · c3: fail", failed_sec)
        self.assertIn("Identical failure across c1, c2, c3; showing c1", failed_sec)
        self.assertNotIn("#### J02", failed_sec)

        # J02 appears once in Blocked / infra (harness) with triage verdict + journey_fix.
        self.assertEqual(infra_sec.count("#### J02 "), 1)
        self.assertIn("**Rotations**: c1: infra · c2: infra · c3: infra", infra_sec)
        self.assertIn("**Triage verdict**: `infra` — J02 omits --pin", infra_sec)
        self.assertIn("**Journey fix** (`journeys/J02.json`): Missing --pin flag", infra_sec)
        self.assertIn("Issues #23", infra_sec)

        # Passed steps for J01 collapsed into a single <details>.
        self.assertEqual(passed_sec.count("J01 Install"), 1)
        self.assertIn("passed steps only · c1, c2, c3", passed_sec)

    def test_explorer_runs_render_with_context_transcript_screenshots_and_sub_issues(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for goal_id in ("connect-three", "broken-flow"):
                gdir = root / "explore" / goal_id
                (gdir / "screenshots").mkdir(parents=True)
                (gdir / "workspace.json").write_text(
                    json.dumps({"hosts": ["c1", "c2", "c3"], "goal_title": f"Goal {goal_id}"}),
                    encoding="utf-8",
                )
                (gdir / "brief.md").write_text(
                    f"# Brief\n\n## Your Goal\n\nDo {goal_id} cleanly.\n\n## Rules (First-Time User Persona)\n\n1. Docs only.\n",
                    encoding="utf-8",
                )
                (gdir / "transcript.jsonl").write_text(
                    json.dumps(
                        {
                            "host": "c1",
                            "cmd": ["orbist", "--help"],
                            "exit_code": 0,
                            "duration_ms": 420,
                            "stdout": "Usage: orbist",
                            "stderr": "",
                        }
                    )
                    + "\n",
                    encoding="utf-8",
                )
            (root / "explore" / "broken-flow" / "screenshots" / "err.png").write_bytes(
                base64.b64decode(
                    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRz0AAAAASUVORK5CYII="
                )
            )
            data = {
                "round_id": "20261215T122105Z",
                "sha": "0862484",
                "branch": "datamonsterr/build-everything",
                "tier": "containers",
                "coordinator": "tophost",
                "overall_result": "fail",
                "journeys": [],
                "explorer_runs": [
                    {
                        "goal": "connect-three",
                        "status": "pass",
                        "steps_taken": 1,
                        "time_to_goal_s": 42,
                        "transcript": str(root / "explore" / "connect-three" / "transcript.jsonl"),
                        "screenshots": [],
                        "friction": [
                            {
                                "kind": "ux",
                                "severity": "high",
                                "title": "Help omits --headless",
                                "what_happened": "Missing flag",
                                "expected": "Show --headless",
                            }
                        ],
                    },
                    {
                        "goal": "broken-flow",
                        "status": "blocked",
                        "steps_taken": 2,
                        "time_to_goal_s": 19,
                        "transcript": "explore/broken-flow/transcript.jsonl",
                        "screenshots": [],
                        "friction": [],
                    },
                ],
                "findings": [],
            }
            evidence.prepare_artifacts(data, root, "datamonsterr/orbist")
            actions = [
                {
                    "goal": "connect-three",
                    "journey_id": "EXPLORE-connect-three",
                    "issue_ref": "#24",
                    "title": "[UX] Help omits --headless",
                    "raw_title": "Help omits --headless",
                }
            ]
            body = build_round_body(data, [], actions)
            failed_sec, rest = body.split("### Blocked / infra (harness)")
            passed_sec = rest.split("### Passed")[1]

            # Blocked explorer goal renders in Failed with embedded screenshot + transcript link.
            self.assertIn("#### Explorer: broken-flow · blocked · 2 steps · 19s", failed_sec)
            self.assertIn("persona=First-Time User Persona · hosts=c1, c2, c3", failed_sec)
            self.assertIn("> Do broken-flow cleanly.", failed_sec)
            self.assertIn("orbist --help", failed_sec)
            self.assertIn("err.png?raw=true", failed_sec)
            self.assertIn("transcript.jsonl)", failed_sec)

            # Passed explorer goal renders in Passed with linked sub-issue in friction list.
            self.assertIn("<details><summary>Explorer: connect-three · pass · 1 steps · 42s</summary>", passed_sec)
            self.assertIn("Help omits --headless (#24)", passed_sec)
            self.assertIn("transcript.jsonl)", passed_sec)

    def test_detect_open_pr_find_fix_prs_and_update_round_issue_idempotent(self) -> None:
        with mock.patch(
            "lib.reporting.subprocess.run",
            return_value=mock.Mock(returncode=0, stdout='[{"number": 7}]'),
        ) as run_mock:
            self.assertEqual(detect_open_pr("datamonsterr/build-everything", "datamonsterr/orbist"), 7)
            self.assertIn("--head", run_mock.call_args.args[0])

        pr_list_json = json.dumps(
            [
                {"number": 19, "title": "fix glibc", "body": "Fixes #17"},
                {"number": 25, "title": "fix version flag", "body": "Fixes #22"},
            ]
        )
        with mock.patch(
            "lib.reporting.subprocess.run",
            return_value=mock.Mock(returncode=0, stdout=pr_list_json),
        ):
            prs = find_fix_prs(
                "datamonsterr/orbist",
                [22, 23],
                {"findings": [{"related_pr": "#19"}]},
            )
            self.assertEqual(len(prs), 2)
            self.assertTrue(any("#25" in p and "Fixes #22" in p for p in prs))
            self.assertTrue(any("#19" in p for p in prs))

        # Verify update_round_issue patches #21, posts PR comment once, and skips on second run.
        round_data = {
            "round_id": "20261215T122105Z",
            "date": "2026-12-15",
            "sha": "0862484",
            "branch": "datamonsterr/build-everything",
            "pr_number": None,
            "tier": "containers",
            "coordinator": "tophost",
            "partial": True,
            "overall_result": "fail",
            "journeys": [],
            "findings": [
                {
                    "kind": "bug",
                    "case": "N08",
                    "journey_id": "J01",
                    "failure_class": "product",
                    "fingerprint": "J01|verify|err",
                    "title": "Version exits 1",
                    "related_pr": "#19",
                }
            ],
        }
        posted_comments: list[dict[str, str]] = []
        patched_payloads: list[dict[str, str]] = []

        def fake_gh_api(endpoint, *, method="GET", payload=None):
            if endpoint.endswith("/issues/21/sub_issues?per_page=100"):
                return [
                    {
                        "number": 22,
                        "id": 2200,
                        "title": "[N08] Version exits 1",
                        "body": "body\n<!-- multidevice-test-fingerprint: J01|verify|err -->",
                    }
                ]
            if endpoint.endswith("/issues/21") and method == "PATCH":
                patched_payloads.append(payload)
                return {"number": 21}
            if endpoint.endswith("/issues/7/comments?per_page=100"):
                return posted_comments
            if endpoint.endswith("/issues/7/comments") and method == "POST":
                entry = {"body": payload["body"], "html_url": "https://github.com/datamonsterr/orbist/pull/7#issuecomment-1"}
                posted_comments.append(entry)
                return entry
            raise AssertionError(f"Unexpected gh api call: {method} {endpoint}")

        with (
            mock.patch("lib.reporting._gh_api", side_effect=fake_gh_api),
            mock.patch("lib.reporting.list_open_issues", return_value=[]),
            mock.patch("lib.reporting.detect_open_pr", return_value=7),
            mock.patch("lib.reporting.find_fix_prs", return_value=["#19 — fix glibc"]),
        ):
            res1 = update_round_issue(round_data, repo="datamonsterr/orbist", round_issue_number=21)
            self.assertEqual(res1["pr_number"], 7)
            self.assertFalse(res1["pr_comment_skipped"])
            self.assertEqual(len(posted_comments), 1)
            self.assertIn(pr_comment_marker(round_data), posted_comments[0]["body"])
            self.assertIn("#19 — fix glibc", posted_comments[0]["body"])
            self.assertEqual(
                patched_payloads[0]["title"],
                "Round 2026-12-15 12:21Z @ 0862484 (PR #7) [partial]",
            )

            # Second run must skip posting a duplicate PR comment.
            res2 = update_round_issue(round_data, repo="datamonsterr/orbist", round_issue_number=21)
            self.assertTrue(res2["pr_comment_skipped"])
            self.assertEqual(len(posted_comments), 1)

        # Check non-hex fingerprint extraction works too.
        self.assertEqual(
            extract_fingerprint("<!-- multidevice-test-fingerprint: J01|verify-insta -->"),
            "J01|verify-insta",
        )

    def test_verify_fix_pass_posts_to_pr_and_matching_source_issues_and_persists(self) -> None:
        png_bytes = base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRz0AAAAASUVORK5CYII="
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            source_dir = root / "source-round"
            source_dir.mkdir()
            source_round = {
                "round_id": "20261215T120000Z",
                "sha": "aaa1111",
                "filed_issues": {
                    "repo": "datamonsterr/orbist",
                    "parent_issue_number": 10,
                    "round_issue_number": 21,
                    "issues": [
                        {"number": 22, "issue_ref": "#22", "kind": "bug", "title": "[N02] Worker stalls"},
                        {"number": 23, "issue_ref": "#23", "kind": "ux", "title": "[I02] Missing cue"},
                    ],
                },
            }
            (source_dir / "round.json").write_text(json.dumps(source_round, indent=2), encoding="utf-8")

            new_dir = root / "verify-round"
            (new_dir / "evidence" / "J03" / "relay-fallback").mkdir(parents=True)
            (new_dir / "evidence" / "J03" / "relay-fallback" / "check.png").write_bytes(png_bytes)
            new_round = {
                "round_id": "20261215T140000Z",
                "date": "2026-12-15",
                "sha": "deadbeef1234",
                "branch": "fix/issue-22",
                "tier": "containers",
                "coordinator": "c1",
                "partial": True,
                "overall_result": "partial",
                "verifies_round": str(source_dir),
                "fix_pr": 45,
                "canaries": ["ORBIST-CANARY-SECRET"],
                "journeys": [
                    {
                        "id": "J03",
                        "title": "Relay fallback",
                        "spec_cases": ["N02"],
                        "tier": "containers",
                        "coordinator": "c1",
                        "status": "pass",
                        "steps": [
                            {
                                "step_id": "relay-fallback",
                                "host": "c1",
                                "action": "exec",
                                "status": "pass",
                                "reason": "ok",
                                "input": {"argv": ["orbist", "status"], "host": "c1"},
                                "output": {
                                    "exit_code": 0,
                                    "duration_seconds": 1.2,
                                    "stdout_tail": "connected via relay ORBIST-CANARY-SECRET",
                                },
                                "artifacts": ["evidence/J03/relay-fallback/check.png"],
                            }
                        ],
                    }
                ],
            }
            evidence.prepare_artifacts(new_round, new_dir, "datamonsterr/orbist")

            comments_by_num: dict[int, list[dict[str, str]]] = {45: [], 22: []}

            def fake_gh_api(endpoint, *, method="GET", payload=None):
                if endpoint == "repos/datamonsterr/orbist/pulls/45" and method == "GET":
                    return {
                        "number": 45,
                        "title": "Fix relay fallback",
                        "body": "Fixes #22\nAlso Fixes #999 (unrelated issue)",
                    }
                for num in (45, 22):
                    if endpoint == f"repos/datamonsterr/orbist/issues/{num}/comments?per_page=100":
                        return comments_by_num[num]
                    if endpoint == f"repos/datamonsterr/orbist/issues/{num}/comments" and method == "POST":
                        entry = {
                            "body": payload["body"],
                            "html_url": f"https://github.com/datamonsterr/orbist/issues/{num}#issuecomment-1",
                        }
                        comments_by_num[num].append(entry)
                        return entry
                raise AssertionError(f"Unexpected gh api call: {method} {endpoint}")

            with mock.patch("lib.reporting._gh_api", side_effect=fake_gh_api):
                res1 = execute_verify_fix(new_round, repo="datamonsterr/orbist", pr_number=45)
                self.assertTrue(res1["passed"])
                self.assertEqual(res1["matched_issues"], [22])
                self.assertFalse(res1["pr_comment_skipped"])
                self.assertEqual(len(res1["issue_comments"]), 1)
                self.assertEqual(res1["issue_comments"][0]["issue_number"], 22)
                self.assertFalse(res1["issue_comments"][0]["skipped"])
                self.assertEqual(len(comments_by_num[45]), 1)
                self.assertEqual(len(comments_by_num[22]), 1)

                posted = comments_by_num[45][0]["body"]
                self.assertIn("Fix verification PASS: PR #45", posted)
                self.assertIn("deadbeef1234", posted)
                self.assertIn("check.png?raw=true", posted)
                self.assertIn(verify_fix_comment_marker(45, new_round), posted)
                self.assertNotIn("ORBIST-CANARY-SECRET", posted)

                # Source round.json persists verified_fixes["45"] for autopilot.
                updated_source = json.loads((source_dir / "round.json").read_text(encoding="utf-8"))
                self.assertEqual(
                    updated_source["verified_fixes"]["45"],
                    {"sha": "deadbeef1234", "issues": [22], "passed": True},
                )

                # Re-running is idempotent (no duplicate comments).
                res2 = execute_verify_fix(new_round, repo="datamonsterr/orbist", pr_number=45)
                self.assertTrue(res2["pr_comment_skipped"])
                self.assertTrue(res2["issue_comments"][0]["skipped"])
                self.assertEqual(len(comments_by_num[45]), 1)
                self.assertEqual(len(comments_by_num[22]), 1)

    def test_verify_fix_no_false_passes_on_skipped_or_failed_journeys(self) -> None:
        base_pass = {
            "round_id": "20261215T150000Z",
            "sha": "1234567",
            "overall_result": "pass",
            "journeys": [{"id": "J03", "status": "pass", "steps": [{"step_id": "s1", "status": "pass"}]}],
        }
        passed, reasons = evaluate_verify_fix_pass(base_pass)
        self.assertTrue(passed)
        self.assertEqual(reasons, [])

        # Partial flag with genuinely passing executed journey is allowed.
        partial_pass = dict(base_pass, partial=True, overall_result="partial")
        self.assertTrue(evaluate_verify_fix_pass(partial_pass)[0])

        # Every skipped / empty / non-passing case must fail.
        non_passing_cases = [
            ("empty journeys with overall pass", {"overall_result": "pass", "journeys": []}),
            ("skipped journey status", {"overall_result": "pass", "journeys": [{"id": "J03", "status": "skipped"}]}),
            ("not-implemented journey", {"overall_result": "partial", "journeys": [{"id": "J03", "status": "not-implemented"}]}),
            ("stale journey", {"overall_result": "partial", "journeys": [{"id": "J03", "status": "stale"}]}),
            ("blocked journey", {"overall_result": "blocked", "journeys": [{"id": "J03", "status": "blocked"}]}),
            ("infra_error journey", {"overall_result": "infra_error", "journeys": [{"id": "J03", "status": "infra_error"}]}),
            ("failed journey", {"overall_result": "fail", "journeys": [{"id": "J03", "status": "fail"}]}),
            (
                "skipped step inside passing journey",
                {
                    "overall_result": "pass",
                    "journeys": [
                        {"id": "J03", "status": "pass", "steps": [{"step_id": "s1", "status": "skipped"}]}
                    ],
                },
            ),
            ("skipped_journeys list non-empty", {**base_pass, "skipped_journeys": ["J12"]}),
            ("budget stop triggered", {**base_pass, "budget_stop_reason": "wall clock exceeded"}),
            ("missing requested journey in only", {**base_pass, "only": ["J03", "J12"]}),
            ("blocked explorer run", {**base_pass, "explorer_runs": [{"goal": "connect-three", "status": "blocked"}]}),
        ]
        for label, data in non_passing_cases:
            with self.subTest(label=label):
                ok, why = evaluate_verify_fix_pass(data)
                self.assertFalse(ok, f"Expected False for {label}")
                self.assertTrue(why, f"Expected failure reason for {label}")

        # Verify FAIL is persisted to source round.json on skipped journey.
        with tempfile.TemporaryDirectory() as tmp:
            source_dir = Path(tmp).resolve()
            (source_dir / "round.json").write_text(
                json.dumps({"filed_issues": {"issues": [{"number": 30}]}}),
                encoding="utf-8",
            )
            skipped_round = {
                "round_id": "20261215T150100Z",
                "sha": "bad5678",
                "verifies_round": str(source_dir),
                "fix_pr": 50,
                "overall_result": "pass",
                "journeys": [{"id": "J03", "status": "skipped"}],
            }
            posted: list[str] = []

            def fake_gh_api(endpoint, *, method="GET", payload=None):
                if endpoint == "repos/datamonsterr/orbist/pulls/50":
                    return {"number": 50, "body": "Closes #30"}
                if endpoint.endswith("/comments?per_page=100"):
                    return []
                if endpoint.endswith("/comments") and method == "POST":
                    posted.append(payload["body"])
                    return {"html_url": "https://example.invalid/comment/1"}
                raise AssertionError(f"Unexpected call: {method} {endpoint}")

            with mock.patch("lib.reporting._gh_api", side_effect=fake_gh_api):
                res = execute_verify_fix(skipped_round, repo="datamonsterr/orbist", pr_number=50)
                self.assertFalse(res["passed"])
                self.assertEqual(res["matched_issues"], [30])
                self.assertEqual(len(posted), 2)
                self.assertIn("Fix verification FAIL: PR #50", posted[0])
                self.assertIn("J03 status is `skipped`", posted[0])
                updated = json.loads((source_dir / "round.json").read_text(encoding="utf-8"))
                self.assertEqual(
                    updated["verified_fixes"]["50"],
                    {"sha": "bad5678", "issues": [30], "passed": False},
                )

    def test_verify_fix_cli_dry_run_and_validation(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            source_dir = root / "src"
            source_dir.mkdir()
            source_json = source_dir / "round.json"
            source_orig = {"filed_issues": {"issues": [{"number": 22}, {"number": 23}]}}
            source_json.write_text(json.dumps(source_orig), encoding="utf-8")

            new_dir = root / "new"
            new_dir.mkdir()
            new_json = new_dir / "round.json"
            new_round = {
                "round_id": "20261215T160000Z",
                "sha": "cafebabe",
                "verifies_round": str(source_dir),
                "fix_pr": 45,
                "fix_pr_body": "Fixes #22 and resolves #23 and fixes #999",
                "overall_result": "pass",
                "journeys": [{"id": "J03", "status": "pass"}],
            }
            new_json.write_text(json.dumps(new_round), encoding="utf-8")

            out = subprocess.check_output(
                [
                    sys.executable,
                    "-B",
                    str(SKILL_DIR / "scripts" / "report"),
                    "--verify-fix",
                    "45",
                    "--round-json",
                    str(new_json),
                    "--dry-run",
                    "--repo",
                    "datamonsterr/orbist",
                ],
                text=True,
            )
            plan = json.loads(out)
            self.assertTrue(plan["passed"])
            self.assertEqual(plan["matched_issues"], [22, 23])
            self.assertEqual(
                plan["verified_fix_record"],
                {"sha": "cafebabe", "issues": [22, 23], "passed": True},
            )
            # Dry-run must not mutate source round.json.
            self.assertEqual(json.loads(source_json.read_text(encoding="utf-8")), source_orig)

            # Validation errors: mismatched fix_pr and missing verifies_round.
            with self.assertRaises(ValueError):
                execute_verify_fix(new_round, repo="datamonsterr/orbist", pr_number=46)
            no_src = dict(new_round)
            no_src.pop("verifies_round")
            with self.assertRaises(ValueError):
                execute_verify_fix(no_src, repo="datamonsterr/orbist", pr_number=45)

    def test_existing_report_embeds_j12_png_step_artifacts(self) -> None:
        png_bytes = base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRz0AAAAASUVORK5CYII="
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            main_png = root / "evidence" / "J12" / "snapshot-main-stage" / "j12-main.png"
            dev_png = root / "evidence" / "J12" / "snapshot-cards-and-devices" / "j12-devices.png"
            main_png.parent.mkdir(parents=True)
            dev_png.parent.mkdir(parents=True)
            main_png.write_bytes(png_bytes)
            dev_png.write_bytes(png_bytes)

            data = {
                "round_id": "20261215T170000Z",
                "date": "2026-12-15",
                "sha": "abcdef1234",
                "branch": "datamonsterr/harlequin",
                "tier": "real",
                "coordinator": "thinkbook",
                "overall_result": "pass",
                "journeys": [
                    {
                        "id": "J12",
                        "title": "Desktop UI/UX walk",
                        "spec_cases": ["I02", "N01"],
                        "tier": "real",
                        "coordinator": "thinkbook",
                        "status": "pass",
                        "steps": [
                            {
                                "step_id": "snapshot-main-stage",
                                "host": "thinkbook",
                                "action": "exec",
                                "status": "pass",
                                "input": {"argv": ["orbist", "discover:--snapshot", "main"], "host": "thinkbook"},
                                "output": {"exit_code": 0, "duration_seconds": 1.0},
                                "artifacts": ["evidence/J12/snapshot-main-stage/j12-main.png"],
                            },
                            {
                                "step_id": "snapshot-cards-and-devices",
                                "host": "thinkbook",
                                "action": "exec",
                                "status": "pass",
                                "input": {"argv": ["orbist", "discover:--snapshot", "devices"], "host": "thinkbook"},
                                "output": {"exit_code": 0, "duration_seconds": 1.1},
                                "artifacts": ["evidence/J12/snapshot-cards-and-devices/j12-devices.png"],
                            },
                            {
                                "step_id": "collect-desktop-logs",
                                "host": "thinkbook",
                                "action": "collect_logs",
                                "status": "pass",
                                "input": {"host": "thinkbook"},
                                "output": {"exit_code": 0, "duration_seconds": 0.4},
                                "artifacts": [],
                            },
                        ],
                    }
                ],
                "findings": [
                    {
                        "kind": "ux",
                        "case": "I02",
                        "journey_id": "J12",
                        "failure_class": "product",
                        "title": "Devices rail spacing too tight",
                    }
                ],
            }
            evidence.prepare_artifacts(data, root, "datamonsterr/orbist")
            plan = build_report_plan(data, repo="datamonsterr/orbist")

            round_body = plan["round_issue"]["create_payload"]["body"]
            self.assertIn("![snapshot-main-stage](", round_body)
            self.assertIn("j12-main.png?raw=true)", round_body)
            self.assertIn("![snapshot-cards-and-devices](", round_body)
            self.assertIn("j12-devices.png?raw=true)", round_body)

            finding_body = plan["findings"][0]["create_payload"]["body"]
            self.assertIn("![snapshot-main-stage](", finding_body)
            self.assertIn("j12-main.png?raw=true)", finding_body)
            self.assertIn("![snapshot-cards-and-devices](", finding_body)
            self.assertIn("j12-devices.png?raw=true)", finding_body)


if __name__ == "__main__":
    unittest.main()
