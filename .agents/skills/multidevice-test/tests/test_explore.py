"""Unit tests for explorer workspace generation, anti-leakage, and transcript shim."""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

SKILL_DIR = Path(__file__).resolve().parents[1]
SCRIPTS_DIR = SKILL_DIR / "scripts"
sys.path.insert(0, str(SCRIPTS_DIR))

from lib.explore_workspace import (  # noqa: E402
    cleanup_explorer_environment,
    detect_round_tier,
    find_source_leaks,
    prepare_explorer_workspace,
    resolve_goal_for_tier,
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

    def test_tier_host_mapping_for_containers_and_real(self) -> None:
        self.assertEqual(resolve_goal_for_tier("connect-three", "containers")["hosts"], ["c1", "c2", "c3"])
        self.assertEqual(resolve_goal_for_tier("run-remote-task", "containers")["hosts"], ["c1", "c2"])
        self.assertEqual(resolve_goal_for_tier("offline-visibility", "containers")["hosts"], ["c1", "c2", "c3"])
        self.assertEqual(resolve_goal_for_tier("revoke-rejoin", "containers")["hosts"], ["c1", "c2", "c3"])

        self.assertEqual(
            resolve_goal_for_tier("connect-three", "real")["hosts"],
            ["thinkbook", "dat-home", "tophost"],
        )
        self.assertEqual(
            resolve_goal_for_tier("run-remote-task", "real")["hosts"],
            ["thinkbook", "tophost"],
        )
        self.assertEqual(
            resolve_goal_for_tier("offline-visibility", "real")["hosts"],
            ["thinkbook", "dat-home", "tophost"],
        )
        self.assertEqual(
            resolve_goal_for_tier("revoke-rejoin", "real")["hosts"],
            ["thinkbook", "dat-home"],
        )

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            round_dir = root / "round"
            round_dir.mkdir()
            (round_dir / "round.json").write_text(json.dumps({"tier": "containers"}), encoding="utf-8")
            self.assertEqual(detect_round_tier(round_dir), "containers")

            checkout = root / "checkout"
            checkout.mkdir()
            meta = prepare_explorer_workspace(
                goal="run-remote-task",
                round_dir=round_dir,
                target_checkout=checkout,
                dry_run=True,
            )
            self.assertEqual(meta["tier"], "containers")
            self.assertEqual(meta["hosts"], ["c1", "c2"])
            brief = Path(meta["brief_path"]).read_text(encoding="utf-8")
            self.assertIn("`c1, c2`", brief)
            self.assertNotIn("dat-home", brief)
            self.assertNotIn("tophost", brief)

    def test_explore_env_prep_inits_missing_hosts_serves_manifest_and_cleanup_resets(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            round_dir = root / "round"
            round_dir.mkdir()
            (round_dir / "round.json").write_text(json.dumps({"tier": "containers"}), encoding="utf-8")
            checkout = root / "checkout"
            checkout.mkdir()

            client = mock.Mock()
            # First goal: c2 probe fails -> triggers hosts/init containers and hosts/serve-release
            def probe_first(host, argv, timeout=15):
                if host == "c2":
                    raise RuntimeError("container not running")
                return {"exit_code": 0}

            client.exec.side_effect = probe_first
            client.init.return_value = {"ok": True, "hosts": [{"name": "c1"}, {"name": "c2"}, {"name": "c3"}]}
            manifest_url = "https://dat-1.ts.net:8443/orbist-test-release/update-manifest.json"
            install_url = "https://dat-1.ts.net:8443/orbist-test-release/install.sh"
            client.serve_release.return_value = {
                "ok": True,
                "manifest_url": manifest_url,
                "install_script_url": install_url,
            }

            meta1 = prepare_explorer_workspace(
                goal="run-remote-task",
                round_dir=round_dir,
                target_checkout=checkout,
                ensure_env=True,
                client=client,
                url_reachable_fn=lambda _u: False,
            )
            client.init.assert_called_once_with("containers")
            client.serve_release.assert_called_once_with(checkout.resolve())
            client.reset.assert_not_called()
            self.assertEqual(meta1["manifest_url"], manifest_url)
            brief1 = Path(meta1["brief_path"]).read_text(encoding="utf-8")
            self.assertIn(manifest_url, brief1)
            self.assertIn(install_url, brief1)
            self.assertEqual(find_source_leaks(brief1, target_checkout=checkout), [])

            # Second goal: hosts are ready and manifest is reachable -> reuses without re-init/re-serve
            client.exec.side_effect = None
            client.exec.return_value = {"exit_code": 0}
            meta2 = prepare_explorer_workspace(
                goal="offline-visibility",
                round_dir=round_dir,
                target_checkout=checkout,
                ensure_env=True,
                client=client,
                url_reachable_fn=lambda u: u == manifest_url,
            )
            self.assertEqual(client.init.call_count, 1)
            self.assertEqual(client.serve_release.call_count, 1)
            self.assertEqual(meta2["manifest_url"], manifest_url)
            self.assertIn(manifest_url, Path(meta2["brief_path"]).read_text(encoding="utf-8"))

            # Cleanup runs hosts/reset once after explorer phase and marks cleanup_done=True
            client.reset.return_value = {"ok": True}
            cleanup_res = cleanup_explorer_environment(
                round_dir=round_dir,
                tier="containers",
                client=client,
            )
            self.assertTrue(cleanup_res["ok"])
            client.reset.assert_called_once_with("containers")
            env_state = json.loads((round_dir / "explore" / ".env.json").read_text(encoding="utf-8"))
            self.assertTrue(env_state["cleanup_done"])

            # CLI --cleanup --dry-run succeeds without touching hosts
            proc = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPTS_DIR / "explore"),
                    "--cleanup",
                    "--round-dir",
                    str(round_dir),
                    "--dry-run",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)
            payload = json.loads(proc.stdout)
            self.assertTrue(payload["ok"])
            self.assertEqual(payload["action"], "cleanup")
            self.assertEqual(payload["tier"], "containers")


if __name__ == "__main__":
    unittest.main()
