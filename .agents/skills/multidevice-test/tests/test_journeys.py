"""Unit tests for journey schema validation, command resolution, and filtering."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

SKILL_DIR = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SKILL_DIR / "scripts"))

from lib.journeys import (  # noqa: E402
    JourneyValidationError,
    allocate_journey_ports,
    extract_captures,
    filter_journeys,
    find_unresolved_placeholders,
    human_tiers,
    load_journeys,
    resolve_journey,
    validate_journey,
)


class JourneyTests(unittest.TestCase):
    def test_all_shipped_journeys_are_valid(self) -> None:
        journeys = load_journeys(SKILL_DIR / "journeys")
        self.assertGreaterEqual(len(journeys), 12)
        all_cases = {c for j in journeys for c in j["spec_cases"]}
        for required_case in ("I01", "I02", "I06", "I07", "N01", "N02", "N03", "N04", "N05", "N06", "N08", "N10", "N11", "N12"):
            self.assertIn(required_case, all_cases, f"missing journey coverage for {required_case}")

    def test_invalid_journey_rejected(self) -> None:
        with self.assertRaises(JourneyValidationError):
            validate_journey({"id": "J99"})

    def test_missing_command_marks_not_implemented(self) -> None:
        journey = validate_journey(
            {
                "id": "J99",
                "title": "Test",
                "spec_cases": ["N02"],
                "tiers": ["containers"],
                "required_commands": ["orbist-headless nonexistent"],
                "needs_human": False,
                "timeout_seconds": 60,
                "steps": [
                    {
                        "id": "s1",
                        "action": "exec",
                        "description": "run",
                        "command": ["orbist-headless", "nonexistent"],
                    }
                ],
            }
        )
        res = resolve_journey(journey, {"orbist-headless": {"options": ["--help"]}})
        self.assertEqual(res["status"], "not-implemented")
        self.assertEqual(res["missing_commands"], ["orbist-headless nonexistent"])

    def test_discover_flag_resolution_and_stale_detection(self) -> None:
        journey = validate_journey(
            {
                "id": "J98",
                "title": "Discover test",
                "spec_cases": ["N02"],
                "tiers": ["containers"],
                "required_commands": ["orbist-headless worker"],
                "needs_human": False,
                "timeout_seconds": 60,
                "steps": [
                    {
                        "id": "s1",
                        "action": "exec",
                        "description": "run worker",
                        "command": [
                            "orbist-headless",
                            "worker",
                            "discover:--join",
                            "tok",
                            "discover:--drifted-flag",
                        ],
                    }
                ],
            }
        )
        discovered = {"orbist-headless worker": {"options": ["--join", "--once"]}}
        res_stale = resolve_journey(journey, discovered)
        self.assertEqual(res_stale["status"], "stale")
        self.assertEqual(len(res_stale["unresolved_flags"]), 1)
        self.assertEqual(res_stale["unresolved_flags"][0]["flag"], "--drifted-flag")

        discovered["orbist-headless worker"]["options"].append("--drifted-flag")
        res_ready = resolve_journey(journey, discovered)
        self.assertEqual(res_ready["status"], "ready")
        self.assertEqual(
            res_ready["resolved_steps"][0]["command"],
            ["orbist-headless", "worker", "--join", "tok", "--drifted-flag"],
        )

    def test_filter_journeys_tier_only_and_rerun(self) -> None:
        journeys = load_journeys(SKILL_DIR / "journeys")
        containers = filter_journeys(journeys, tier="containers")
        self.assertTrue(all("containers" in j["tiers"] for j in containers))
        only = filter_journeys(journeys, only=["J01", "J08"])
        self.assertEqual([j["id"] for j in only], ["J01", "J08"])
        rerun = filter_journeys(journeys, rerun_failed_ids={"J03"})
        self.assertEqual([j["id"] for j in rerun], ["J03"])

    def test_port_allocation_is_deterministic_and_disjoint(self) -> None:
        seen: set[str] = set()
        for rot in range(3):
            for j_idx in range(12):
                ports = allocate_journey_ports(j_idx, rot)
                block = {ports[f"port_{k}"] for k in range(10)}
                self.assertEqual(len(block), 10)
                self.assertTrue(seen.isdisjoint(block))
                seen.update(block)
        self.assertEqual(allocate_journey_ports(2, 1), allocate_journey_ports(2, 1))

    def test_capture_and_unresolved_placeholders(self) -> None:
        captured, errors = extract_captures(
            {
                "token": r"offer {worker} (?P<token>\S+)",
                "fp": r"^([A-Za-z0-9_-]{8,})$",
            },
            "abcdef123456\noffer c3 tok_xyz987\nlistening 172.18.0.2:14010\n",
            {"worker": "c3"},
        )
        self.assertEqual(errors, [])
        self.assertEqual(captured, {"token": "tok_xyz987", "fp": "abcdef123456"})
        self.assertEqual(
            find_unresolved_placeholders(["--join", "{pairing_token}", "--pin", "{coord}={fp}"]),
            ["{coord}", "{fp}", "{pairing_token}"],
        )

    def test_background_and_capture_schema_validation(self) -> None:
        with self.assertRaises(JourneyValidationError):
            validate_journey(
                {
                    "id": "J97",
                    "title": "Bad bg",
                    "spec_cases": ["N02"],
                    "tiers": ["containers"],
                    "required_commands": [],
                    "needs_human": False,
                    "timeout_seconds": 30,
                    "steps": [
                        {
                            "id": "s1",
                            "action": "netfault",
                            "description": "bad",
                            "background": True,
                        }
                    ],
                }
            )
        with self.assertRaises(JourneyValidationError):
            validate_journey(
                {
                    "id": "J96",
                    "title": "Bad regex",
                    "spec_cases": ["N02"],
                    "tiers": ["containers"],
                    "required_commands": [],
                    "needs_human": False,
                    "timeout_seconds": 30,
                    "steps": [
                        {
                            "id": "s1",
                            "action": "exec",
                            "description": "bad capture",
                            "command": ["true"],
                            "capture": {"tok": "[unclosed"},
                        }
                    ],
                }
            )


    def test_human_tiers_limit_human_steps_to_their_tiers(self) -> None:
        shipped = {j["id"]: j for j in load_journeys(SKILL_DIR / "journeys")}
        self.assertEqual(human_tiers(shipped["J05"]), ["real"])
        self.assertEqual(human_tiers(shipped["J11"]), ["real"])
        self.assertEqual(human_tiers(shipped["J02"]), [])
        human_steps = [s for s in shipped["J05"]["steps"] if s["action"] == "human"]
        self.assertTrue(human_steps)
        self.assertTrue(all(s.get("tiers") == ["real"] for s in human_steps))

        base = {
            "id": "J98",
            "title": "Tiered",
            "spec_cases": ["N02"],
            "tiers": ["containers", "real"],
            "required_commands": [],
            "needs_human": True,
            "timeout_seconds": 60,
            "steps": [{"id": "ask", "action": "human", "description": "ask", "tiers": ["real"]}],
        }
        self.assertEqual(human_tiers(validate_journey(dict(base, human_tiers=["real"]))), ["real"])
        for bad in (
            dict(base, human_tiers=["phone"]),
            dict(base, human_tiers=["real"], needs_human=False),
            dict(base, steps=[{"id": "ask", "action": "human", "description": "ask", "tiers": []}]),
        ):
            with self.assertRaises(JourneyValidationError):
                validate_journey(bad)


if __name__ == "__main__":
    unittest.main()
