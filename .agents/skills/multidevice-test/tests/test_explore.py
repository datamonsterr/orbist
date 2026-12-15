"""Unit tests for explorer workspace generation, anti-leakage, and transcript shim."""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SKILL_DIR = Path(__file__).resolve().parents[1]
SCRIPTS_DIR = SKILL_DIR / "scripts"
sys.path.insert(0, str(SCRIPTS_DIR))

from lib.explore_workspace import (  # noqa: E402
    find_source_leaks,
    prepare_explorer_workspace,
    sanitize_user_doc,
)


class ExploreWorkspaceTests(unittest.TestCase):
    def test_sanitize_and_workspace_have_no_source_leakage(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            checkout = root / "product-checkout"
            (checkout / "crates" / "engine" / "src").mkdir(parents=True)
            (checkout / "crates" / "engine" / "src" / "main.rs").write_text(
                "fn main() { /* SECRET_INTERNAL_CODE */ }\n", encoding="utf-8"
            )
            (checkout / "README.md").write_text(
                "# Orbist\n\n"
                "Install Orbist on your machines.\n"
                "- [Placement](crates/routing) routes tasks.\n"
                "- See [protocol](docs/adr/0007-phone-wire-and-trust.md).\n"
                "Internal path: crates/domain/src/lib.rs\n"
                "User command: `orbist-headless --help`\n",
                encoding="utf-8",
            )
            site_docs = checkout / "site" / "src" / "content" / "docs" / "docs"
            site_docs.mkdir(parents=True)
            (site_docs / "installation.md").write_text(
                "---\ntitle: Install\n---\n\nRun the one-line installer.\n",
                encoding="utf-8",
            )
            rel_dir = checkout / "target" / "release"
            rel_dir.mkdir(parents=True)
            fake_cli = rel_dir / "orbist-headless"
            fake_cli.write_text("#!/bin/sh\necho 'Usage: orbist-headless <COMMAND>'\n", encoding="utf-8")
            fake_cli.chmod(0o755)

            round_dir = root / "round"
            meta = prepare_explorer_workspace(
                goal="connect-three",
                round_dir=round_dir,
                target_checkout=checkout,
                dry_run=True,
            )

            self.assertTrue(meta["ok"])
            self.assertTrue(meta["leak_check_passed"])
            self.assertIn("README", meta["docs_included"])
            self.assertIn("Site doc: docs/installation.md", meta["docs_included"])
            self.assertIn("orbist-headless", meta["cli_help_included"])

            brief = Path(meta["brief_path"]).read_text(encoding="utf-8")
            self.assertEqual(find_source_leaks(brief, target_checkout=checkout), [])
            self.assertIn("Install Orbist on your machines.", brief)
            self.assertIn("Run the one-line installer.", brief)
            self.assertIn("Usage: orbist-headless <COMMAND>", brief)
            self.assertNotIn("SECRET_INTERNAL_CODE", brief)
            self.assertNotIn("crates/", brief)
            self.assertNotIn("docs/adr/", brief)
            self.assertNotIn(str(checkout), brief)
            self.assertTrue(Path(meta["shim_path"]).is_file())
            self.assertTrue(Path(meta["screenshot_shim_path"]).is_file())

    def test_find_source_leaks_detects_violations(self) -> None:
        sample = "Look at crates/routing/src/lib.rs and Cargo.toml and target/release/orbist"
        leaks = find_source_leaks(sample)
        self.assertGreaterEqual(len(leaks), 3)

    def test_sanitize_user_doc_strips_frontmatter_and_secrets(self) -> None:
        raw = "---\ntitle: Demo\n---\nHello\ntoken=ghp_1234567890abcdefghijklmnopqrstuvwxyz\n"
        cleaned = sanitize_user_doc(raw)
        self.assertNotIn("title: Demo", cleaned)
        self.assertNotIn("ghp_1234567890abcdefghijklmnopqrstuvwxyz", cleaned)
        self.assertIn("Hello", cleaned)

    def test_command_recording_shim_appends_redacted_transcript(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            checkout = root / "checkout"
            checkout.mkdir()
            round_dir = root / "round"
            state_dir = root / "state"
            meta = prepare_explorer_workspace(
                goal="connect-three",
                round_dir=round_dir,
                hosts=["thinkbook"],
                target_checkout=checkout,
                dry_run=False,
            )
            env = dict(os.environ)
            env["ORBIST_MDT_STATE_DIR"] = str(state_dir)
            env["ORBIST_CANARY_TEST"] = "ORBIST-CANARY-EXPLORE99"

            proc = subprocess.run(
                [
                    meta["shim_path"],
                    "thinkbook",
                    "--",
                    "sh",
                    "-c",
                    "echo ok-line; echo ORBIST-CANARY-EXPLORE99; echo ghp_1234567890abcdefghijklmnopqrstuvwxyz",
                ],
                capture_output=True,
                text=True,
                env=env,
                timeout=30,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)

            transcript = Path(meta["transcript_path"]).read_text(encoding="utf-8").strip().splitlines()
            self.assertEqual(len(transcript), 1)
            entry = json.loads(transcript[0])
            self.assertEqual(entry["kind"], "exec")
            self.assertEqual(entry["goal"], "connect-three")
            self.assertEqual(entry["host"], "thinkbook")
            self.assertEqual(entry["exit_code"], 0)
            self.assertIn("ok-line", entry["stdout"])
            self.assertNotIn("ORBIST-CANARY-EXPLORE99", entry["stdout"])
            self.assertNotIn("ghp_1234567890abcdefghijklmnopqrstuvwxyz", entry["stdout"])


if __name__ == "__main__":
    unittest.main()
