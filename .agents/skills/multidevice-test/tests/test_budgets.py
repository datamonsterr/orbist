"""Unit tests for tier time budgets, >15 new bugs cap, and error classification."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

SKILL_DIR = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SKILL_DIR / "scripts"))

from lib.budgets import (  # noqa: E402
    CONTAINER_BUDGET_SECONDS,
    FAILURE_INFRA,
    FAILURE_PRODUCT,
    MAX_NEW_BUGS,
    REAL_BUDGET_SECONDS,
    TierBudget,
    classify_error,
    should_retry_error,
)


class BudgetTests(unittest.TestCase):
    def test_container_and_real_time_budgets(self) -> None:
        c_budget = TierBudget.for_tier("containers", start_monotonic=1000.0)
        self.assertEqual(c_budget.time_limit_seconds, CONTAINER_BUDGET_SECONDS)
        self.assertEqual(c_budget.check_stop(now=1000.0 + CONTAINER_BUDGET_SECONDS - 1), (False, None))
        stop, reason = c_budget.check_stop(now=1000.0 + CONTAINER_BUDGET_SECONDS)
        self.assertTrue(stop)
        self.assertIn("containers tier time budget exceeded", reason or "")

        r_budget = TierBudget.for_tier("real", start_monotonic=2000.0)
        self.assertEqual(r_budget.time_limit_seconds, REAL_BUDGET_SECONDS)
        stop, reason = r_budget.check_stop(now=2000.0 + REAL_BUDGET_SECONDS + 5)
        self.assertTrue(stop)
        self.assertIn("real tier time budget exceeded", reason or "")

    def test_new_bug_cap_stops_above_fifteen(self) -> None:
        budget = TierBudget.for_tier("containers", start_monotonic=0.0)
        budget.record_new_bug(MAX_NEW_BUGS)
        self.assertEqual(budget.check_stop(now=10.0), (False, None))
        budget.record_new_bug(1)
        stop, reason = budget.check_stop(now=10.0)
        self.assertTrue(stop)
        self.assertIn("new bug cap exceeded", reason or "")

    def test_rotation_fingerprints(self) -> None:
        budget = TierBudget.for_tier("containers")
        for host in ("c1", "c2", "c3"):
            budget.record_failure("J01", "start", f"Failure on  {host}")
        self.assertEqual(budget.new_bugs, 1)
        budget.record_failure("J02", "start", "failure on c1")
        budget.record_failure("J01", "end", "failure on c1")
        budget.record_failure("J01", "start", "different error")
        self.assertEqual(budget.new_bugs, 4)

    def test_exec_infra(self) -> None:
        for code in (126, 127):
            self.assertEqual(classify_error(code, ""), FAILURE_INFRA)
        for message in ("OCI runtime exec failed", "command not found", "No such file",
                        "binary not found", "missing binary", "GLIBC_2.38' not found"):
            self.assertEqual(classify_error(1, message), FAILURE_INFRA, message)

    def test_error_classification_and_retry_once_rule(self) -> None:
        self.assertEqual(classify_error(255, "ssh: connect to host dat-home: Connection refused"), FAILURE_INFRA)
        self.assertEqual(classify_error(124, "timeout"), FAILURE_INFRA)
        self.assertEqual(classify_error(1, "assertion failed: expected token rejection"), FAILURE_PRODUCT)

        self.assertTrue(should_retry_error(FAILURE_INFRA, attempt=0))
        self.assertFalse(should_retry_error(FAILURE_INFRA, attempt=1))
        self.assertFalse(should_retry_error(FAILURE_PRODUCT, attempt=0))


if __name__ == "__main__":
    unittest.main()
