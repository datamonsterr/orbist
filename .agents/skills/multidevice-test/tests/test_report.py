"""Unit tests for report payload building, dedupe, sub-issue linking, and redaction."""

from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

SKILL_DIR = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SKILL_DIR / "scripts"))

from lib.redaction import REDACTED, redact_text  # noqa: E402
from lib.reporting import (  # noqa: E402
    PARENT_ISSUE_TITLE,
    build_report_plan,
    compute_fingerprint,
    extract_fingerprint,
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


if __name__ == "__main__":
    unittest.main()
