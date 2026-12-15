"""Unit tests for preflight --help discovery and acceptance map readiness."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

SKILL_DIR = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SKILL_DIR / "scripts"))

from lib.preflight_core import (  # noqa: E402
    REQUIRED_CASES,
    discover_binary,
    evaluate_readiness,
    flatten_discovered_commands,
    parse_acceptance_map,
    parse_help_output,
)

SAMPLE_CLAP_ROOT = """\
Usage: orbist-headless <COMMAND>

Commands:
  coordinator  Run coordinator
  worker       Run worker
  standby      Run standby
  witness      Run witness
  help         Print this message

Options:
  -h, --help     Print help
  -V, --version  Print version
"""

SAMPLE_CLAP_WORKER = """\
Usage: orbist-headless worker [OPTIONS] --join <TOKEN>

Options:
      --state <STATE>
      --join <TOKEN>
      --once
  -h, --help
"""

SAMPLE_MOBILE_HELP = """\
orbist-mobile [--bind 127.0.0.1:8443] [--state DIR] [--link-file FILE]
Commands:
  pair            show one QR for five minutes
  remove ID       revoke a phone
  help / quit
"""


class PreflightTests(unittest.TestCase):
    def test_relocated_headless_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text('[workspace]\nmembers=["tools/daemon"]')
            (root / "tools/daemon").mkdir(parents=True)
            (root / "tools/daemon/Cargo.toml").write_text(
                '[package]\nname="daemon"\n[[bin]]\nname="orbist-headless"')
            path = root / "docs/acceptance.md"
            path.parent.mkdir()
            path.write_text("| [N02](product.md#n02) | [Run](../tools/daemon/src/main.rs) | Verify |")
            self.assertTrue(parse_acceptance_map(path)["N02"]["implemented"])

    def test_parse_clap_help(self) -> None:
        parsed = parse_help_output(SAMPLE_CLAP_ROOT)
        self.assertIn("coordinator", parsed["subcommands"])
        self.assertIn("worker", parsed["subcommands"])
        self.assertNotIn("help", parsed["subcommands"])
        self.assertIn("--version", parsed["options"])
        self.assertIn("-h", parsed["options"])

    def test_parse_mobile_help(self) -> None:
        parsed = parse_help_output(SAMPLE_MOBILE_HELP)
        self.assertIn("--link-file", parsed["options"])
        self.assertIn("--state", parsed["options"])
        self.assertIn("pair", parsed["subcommands"])
        self.assertNotIn("help", parsed["subcommands"])

    def test_recursive_discovery_and_flatten(self) -> None:
        responses = {
            ("bin/orbist-headless", "--help"): (0, SAMPLE_CLAP_ROOT, ""),
            ("bin/orbist-headless", "worker", "--help"): (0, SAMPLE_CLAP_WORKER, ""),
            ("bin/orbist-headless", "coordinator", "--help"): (
                0,
                "Usage: orbist-headless coordinator [OPTIONS]\n\nOptions:\n  --state <STATE>\n",
                "",
            ),
            ("bin/orbist-headless", "standby", "--help"): (
                0,
                "Usage: orbist-headless standby [OPTIONS]\n\nOptions:\n  --home <H>\n",
                "",
            ),
            ("bin/orbist-headless", "witness", "--help"): (
                0,
                "Usage: orbist-headless witness [OPTIONS]\n\nOptions:\n  --home <H>\n",
                "",
            ),
        }

        def fake_runner(cmd: list[str], _timeout: int) -> tuple[int, str, str]:
            return responses.get(tuple(cmd), (1, "", "unknown"))

        tree = discover_binary(
            "orbist-headless", Path("bin/orbist-headless"), runner=fake_runner
        )
        flat = flatten_discovered_commands({"orbist-headless": tree})
        self.assertIn("orbist-headless", flat)
        self.assertIn("orbist-headless worker", flat)
        self.assertIn("--join", flat["orbist-headless worker"]["options"])
        self.assertIn("--once", flat["orbist-headless worker"]["options"])

    def test_manifest_uses_embedded_help_even_with_standalone_build(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "orbist").touch()
            (root / "orbist-headless").touch()

            def runner(cmd, timeout):
                if cmd[1:3] == ["--headless", "--help"]:
                    return 0, SAMPLE_CLAP_ROOT, ""
                if cmd[1] == "--headless":
                    return 0, SAMPLE_CLAP_WORKER, ""
                return 0, "Usage: orbist", ""

            result = evaluate_readiness(root, bin_dir=root, manifest_install=True, runner=runner)
            self.assertFalse(result["missing_core_subcommands"])
            self.assertIn("--join", result["commands"]["{headless} worker"]["options"])
            self.assertIn("orbist --headless worker", result["commands"])

    def test_acceptance_map_hard_stop_and_partial(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            docs = root / "docs"
            docs.mkdir()
            # Minimal stub acceptance map (only 1 non-integration link per row)
            rows = [
                "| Case | Evidence | Required |",
                "| --- | --- | --- |",
            ]
            for cid in REQUIRED_CASES:
                rows.append(
                    f"| [{cid}](product.md#{cid.lower()}) | [Stub](../crates/routing/src/lib.rs) | Verify {cid} |"
                )
            (docs / "acceptance.md").write_text("\n".join(rows), encoding="utf-8")

            cases = parse_acceptance_map(docs / "acceptance.md")
            self.assertEqual(len(cases), len(REQUIRED_CASES))
            self.assertFalse(cases["N02"]["implemented"])

            res_strict = evaluate_readiness(root, partial=False)
            self.assertEqual(res_strict["status"], "not_ready")
            self.assertFalse(res_strict["can_proceed"])
            self.assertEqual(set(res_strict["missing_cases"]), set(REQUIRED_CASES))

            res_partial = evaluate_readiness(root, partial=True)
            self.assertEqual(res_partial["status"], "partial")
            self.assertTrue(res_partial["can_proceed"])


if __name__ == "__main__":
    unittest.main()
