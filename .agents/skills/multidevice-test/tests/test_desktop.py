"""J12 fixture build, cross-branch verification, and scoped Wayland cleanup."""

import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"


class DesktopTests(unittest.TestCase):
    def test_socket_path_budget_with_deep_multibyte_state_root(self):
        runpy.run_path(str(SCRIPTS / "run-round"))
        from lib.explore_doctor import _load_hosts_lib
        hosts = _load_hosts_lib()
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp) / ("界" * 70)
            with mock.patch.dict(os.environ, ORBIST_MDT_STATE_DIR=str(state)):
                home = hosts.ensure_thinkbook_home()
                env = hosts.thinkbook_env()
                alias = Path(env["HOME"])
                self.assertTrue(alias.is_symlink())
                self.addCleanup(alias.unlink)
                self.assertEqual(alias.resolve(), home)
                paths = [alias / ".local/share/orbist/local.sock",
                         Path(env["ORBIST_DATA_DIR"]) / "local.sock",
                         Path(env["ORBIST_STATE_DIR"]) / "local.sock"]
                self.assertLess(max(len(os.fsencode(path)) for path in paths), 100)
                self.assertEqual(hosts.thinkbook_env()["HOME"], env["HOME"])

    def test_locked_live_step_and_explorer_skip_capture(self):
        runner = runpy.run_path(str(SCRIPTS / "run-round"))
        from lib.explore_merge import load_explorer_file, merge_into_round
        from lib.reporting import build_report_plan
        with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
            root = Path(tmp)
            loginctl = root / "loginctl"
            loginctl.write_text('#!/bin/sh\nif [ "$1" = show-user ]; then echo 3; else echo yes; fi\n')
            loginctl.chmod(0o700)
            out = root / "live.png"
            command = [str(SCRIPTS / "hosts/screenshot"), "thinkbook", str(out)]
            step = dict(id="live-desktop", action="exec", host="thinkbook",
                        command=command + ["--mode", "live"], expect={"exit_code": 0})
            with mock.patch.dict(os.environ, PATH=tmp + ":" + os.environ["PATH"], ORBIST_MDT_STATE_DIR=tmp):
                result = runner["_run_step"](runner["HostsClient"](SCRIPTS / "hosts"), step,
                                             {"coordinator": "thinkbook"}, {"journey_id": "J12"}, {})
                self.assertEqual(result["status"], "blocked")
                self.assertEqual(result["failure_class"], "environment")
                self.assertIn("needs_human (unlock)", result["reason"])
                proc = subprocess.run(command + ["--transcript", str(root / "transcript.jsonl")],
                                      capture_output=True, text=True)
                self.assertEqual(json.loads(proc.stdout)["status"], "blocked")
            self.assertFalse(out.exists())
            path = root / "findings.json"
            path.write_text(json.dumps(dict(goal="demo", steps_taken=1, time_to_goal_s=1,
                                            status="blocked", friction=[])))
            data, _ = merge_into_round({}, explorer_runs=[load_explorer_file(path)])
            self.assertEqual(data["findings"][0]["failure_class"], "environment")
            self.assertEqual(build_report_plan(data, repo="owner/repo")["findings"], [])

    def test_fix_pr_builds_and_records_only_thinkbook_evidence(self):
        self.check_desktop('[[bin]]\nname="orbist"\n[features]\nsnapshot=[]', True)

    def test_workspace_without_desktop_ignores_excluded_packages(self):
        runpy.run_path(str(SCRIPTS / "run-round"))
        from lib.workspace import snapshot_package
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text(
                '[package]\nname="cli"\n[workspace]\nmembers=[".", "apps/*"]\nexclude=["apps/old"]')
            (root / "apps/old").mkdir(parents=True)
            (root / "apps/old/Cargo.toml").write_text(
                '[package]\nname="old"\n[[bin]]\nname="orbist"\n[features]\nsnapshot=[]')
            self.assertIsNone(snapshot_package(root))

    def test_gpui_snapshot_fallback(self):
        self.check_desktop('[dependencies]\ngpui="1"\n[features]\nsnapshot=[]', True)

    def test_without_snapshot_feature_still_runs_live_and_logs(self):
        self.check_desktop('[[bin]]\nname="orbist"', False)

    def check_desktop(self, manifest, snapshots):
        main = runpy.run_path(str(SCRIPTS / "run-round"))["main"]
        client = mock.Mock()
        client.init.return_value = {"hosts": [{"name": "thinkbook"}]}
        client.install.return_value = {"installed": ["orbist"]}
        client.collect_logs.return_value = {}
        states = []

        def execute(host, argv, timeout):
            self.assertEqual(host, "thinkbook")
            if argv[1] == "--snapshot":
                self.assertEqual(Path(argv[0]), root / "target/snapshot/release/orbist")
                states.append(argv[2])
                out = argv[3]
            else:
                self.assertEqual(argv[:2], [str(SCRIPTS / "hosts/screenshot"), "thinkbook"])
                self.assertEqual(argv[3:], ["--mode", "live"])
                out = argv[2]
            Path(out).write_bytes(b"\x89PNG\r\n\x1a\n" + bytes(4) + b"IEND" + bytes(4))
            if argv[1] == "thinkbook":
                from lib.capture_metadata import mark_window
                mark_window(Path(out))
            return {"exit_code": 0}

        client.exec.side_effect = execute
        readiness = {"commands": {"orbist": {"options": []}}, "can_proceed": True,
                     "status": "partial", "missing_cases": [], "missing_binaries": []}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text('[workspace]\nmembers=["apps/*"]')
            (root / "apps/ui").mkdir(parents=True)
            (root / "apps/ui/Cargo.toml").write_text('[package]\nname="target-desktop"\n' + manifest)
            (root / "round.json").write_text(json.dumps({
                "branch": "tested", "journeys": [{"id": "J12", "status": "fail"},
                                                 {"id": "J01", "status": "fail"}],
            }))
            with (
                mock.patch.dict(main.__globals__, STATE_DIR=root,
                                _prepare_worktree=mock.Mock(return_value=root),
                                HostsClient=mock.Mock(return_value=client),
                                evaluate_readiness=mock.Mock(return_value=readiness),
                                _git_sha=mock.Mock(return_value="fix-sha")),
                mock.patch("shutil.which", return_value="heavy"),
                mock.patch("subprocess.run") as build,
                mock.patch("sys.stdout", new_callable=io.StringIO),
                mock.patch("sys.stderr", new_callable=io.StringIO),
            ):
                self.assertEqual(main(["--pr", "19", "--tier", "real", "--only", "J12",
                                       "--rerun-failed", tmp, "--round-id", "verify-19"]), 0)
            if not snapshots:
                self.assertEqual(build.call_count, 1)
                self.assertEqual(states, [])
                data = json.loads((root / "rounds/verify-19/round.json").read_text())
                self.assertEqual(data["overall_result"], "partial")
                self.assertEqual([step["status"] for step in data["journeys"][0]["steps"]],
                                 ["not-implemented"] * 3 + ["pass", "pass"])
                return
            self.assertEqual(build.call_args_list[1].args[0], [
                "heavy", "cargo", "build", "--release", "-p", "target-desktop",
                "--features", "snapshot", "--target-dir", "target/snapshot",
            ])
            client.reset.assert_called_once_with("real", host="thinkbook")
            client.init.assert_called_once_with("real", host="thinkbook")
            client.serve_release.assert_not_called()
            client.install.assert_called_once_with("thinkbook", "", scp_dir=root / "target/release")
            self.assertEqual(states, ["main-rest", "stack-open", "settings-devices"])
            directory = root / "rounds/verify-19"
            data = json.loads((directory / "round.json").read_text())
            self.assertEqual((data["verifies_round"], data["fix_pr"]), (tmp, 19))
            from lib.evidence import prepare_artifacts
            prepare_artifacts(data, directory, "owner/repo")
            journey, = data["journeys"]
            self.assertEqual(journey["status"], "pass")
            images = [link for s in journey["steps"] for link in s["links"] if link.startswith("![")]
            self.assertEqual(len(images), 1)
            self.assertIn("j12-live.png", images[0])
            self.assertTrue(all("mdt-evidence" in link for link in images))
            from lib.reporting import build_report_plan
            data["findings"] = [{"kind": "ux", "case": "I02", "journey_id": "J12",
                                 "title": "Devices rail spacing too tight"}]
            plan = build_report_plan(data, repo="owner/repo")
            for target in (plan["round_issue"], plan["findings"][0]):
                for image in images:
                    self.assertIn(image, target["create_payload"]["body"])

    def test_verification_includes_ux_findings_on_passing_journeys(self):
        load = runpy.run_path(str(SCRIPTS / "run-round"))["_load_failed_journeys"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "round.json").write_text(json.dumps({
                "journeys": [{"id": "J12", "status": "pass"}],
                "findings": [{"journey_id": "J12", "kind": "ux"}],
            }))
            self.assertEqual(load(root), set())
            self.assertEqual(load(root, include_findings=True), {"J12"})

    def test_live_closes_only_its_window_even_on_grim_failure(self):
        with mock.patch.dict(sys.modules), mock.patch.object(sys, "path", sys.path.copy()):
            sys.modules.pop("lib", None)
            capture = runpy.run_path(str(SCRIPTS / "hosts/screenshot"))["capture_live"]
        lib = capture.__globals__["lib"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "hypr/session").mkdir(parents=True)
            (root / "hypr/session/hyprland.lock").write_text("123\nwayland-1\n")
            window = dict(pid=42, address="0xab", at=[10, 20], size=[800, 600], mapped=True, **{"class": "orbist"})
            request = mock.Mock(side_effect=[b"[]", json.dumps([dict(window, pid=1), window]), json.dumps(window), b"error: lua", b"ok"])
            with (
                mock.patch.dict(capture.__globals__, _hypr_request=request),
                mock.patch.object(lib, "thinkbook_home", return_value=root),
                mock.patch.object(lib, "thinkbook_env", return_value={"XDG_RUNTIME_DIR": tmp, "ORBIST_DATA_DIR": tmp}),
                mock.patch.object(lib, "run_cmd", return_value={"exit_code": 1, "stderr": "grim"}) as grim,
                mock.patch.object(lib, "fail_json", side_effect=SystemExit),
                mock.patch("time.sleep"),
                mock.patch.object(subprocess, "Popen") as popen,
                self.assertRaises(SystemExit),
            ):
                desktop = popen.return_value.__enter__.return_value
                desktop.pid = 42
                desktop.poll.side_effect = [None, None, None, 0]
                capture(root / "live.png")
            self.assertEqual(grim.call_args.args[0][:3], ["grim", "-g", "10,20 800x600"])
            self.assertEqual(request.call_args_list[-2].args[1], "dispatch closewindow address:0xab")
            self.assertIn("pid == 42 and hl.dsp.window.close()", request.call_args.args[1])
            desktop.wait.assert_called_once_with(timeout=5)
            desktop.terminate.assert_not_called()
