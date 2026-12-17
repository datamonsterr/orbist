"""Round execution, installed layouts and infrastructure failures."""

import io
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest import mock


class RoundTests(unittest.TestCase):
    def test_worktree_pins_fetched_commit_and_rejects_failed_fetch(self):
        script = Path(__file__).resolve().parents[1] / "scripts" / "run-round"
        runner = runpy.run_path(str(script))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            origin, local = root / "origin", root / "local"

            def git(*args):
                subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.com",
                                *args], cwd=root, check=True, capture_output=True)

            git("init", "-b", "main", origin)
            git("-C", origin, "commit", "--allow-empty", "-m", "old")
            git("clone", origin, local)
            git("-C", origin, "commit", "--allow-empty", "-m", "merged")
            prepare = runner["_prepare_worktree"]
            args = dict(repo_root=local, state_dir=root, pr_number=None)
            checkout = prepare(**args, branch="main", timestamp="first")
            sha = runner["_git_sha"]
            self.assertNotEqual(sha(local), sha(origin))
            self.assertEqual(sha(checkout), sha(origin))
            git("-C", local, "branch", "local-only")
            with self.assertRaises(subprocess.CalledProcessError):
                prepare(**args, branch="local-only", timestamp="second")

    def test_shared_first_failure(self):
        script = Path(__file__).resolve().parents[1] / "scripts" / "run-round"
        common = runpy.run_path(str(script))["_common_first_failure"]
        first = {"action": "exec", "step_id": "launch", "status": "fail"}
        failed = {"status": "fail", "steps": [first]}
        self.assertTrue(common([failed, failed]))
        self.assertFalse(common([failed, {"status": "pass", "steps": [first]}]))
        self.assertFalse(common([failed, {**failed, "steps": [first, first]}]))


    def run_round(self, client, commands, *args, expected_exit=1):
        script = Path(__file__).resolve().parents[1] / "scripts" / "run-round"
        main = runpy.run_path(str(script))["main"]
        readiness = {
            "commands": commands, "can_proceed": True, "status": "ready",
            "missing_cases": [], "missing_binaries": [],
        }
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.dict(main.__globals__, STATE_DIR=Path(tmp),
                            _open_pr=mock.Mock(return_value=None),
                            HostsClient=mock.Mock(return_value=client),
                            evaluate_readiness=mock.Mock(return_value=readiness),
                            _git_sha=mock.Mock(return_value="abc")),
            mock.patch("sys.stderr", new_callable=io.StringIO) as log,
            mock.patch("sys.stdout", new_callable=io.StringIO) as output,
        ):
            self.assertEqual(main(["--branch", "test", "--source", tmp, "--tier", "containers", *args]), expected_exit)

            result = json.loads(Path(json.loads(output.getvalue())["round_json"]).read_text())
            return result, log.getvalue()

    def test_setup_command_failure_is_infra(self) -> None:
        script = Path(__file__).resolve().parents[1] / "scripts" / "run-round"
        main = runpy.run_path(str(script))["main"]
        client = mock.Mock()
        client.reset.side_effect = main.__globals__["HostCommandError"](
            "reset failed", exit_code=1, failure_class="product"
        )
        result, log = self.run_round(client, {})
        self.assertIn("setup failed (infra)", log)
        self.assertEqual(result["overall_result"], "infra_error")
        self.assertTrue(result["journeys"])
        for journey in result["journeys"]:
            self.assertEqual(journey["status"], "infra_error")
            self.assertEqual(journey["failure_class"], "infra")

    def test_loader_error_stops_after_first_rotation(self):
        client = mock.Mock()
        client.init.return_value = {"hosts": [{"name": "c1"}]}
        client.install.return_value = {"installed": ["/home/test/.local/bin/orbist"]}
        error = "orbist: libc.so.6: version 'GLIBC_2.38' not found"
        client.exec.return_value = {"exit_code": 1, "stderr": error}
        commands = {"orbist": {"options": ["--snapshot"]},
                    "{headless}": {"options": ["--version"]},
                    "{headless} service-unit": {"options": ["--help"]}}
        result, _ = self.run_round(client, commands, "--only", "J01")
        self.assertEqual(client.exec.call_count, 1)
        self.assertEqual(client.exec.call_args.args[1], ["orbist", "--version"])
        self.assertEqual(result["overall_result"], "infra_error")
        candidate, = result["finding_candidates"]
        self.assertIn("install", candidate["tags"])
        self.assertEqual(candidate["evidence"], [error])
        self.assertEqual(result["findings"], [])

    def test_ci_rotations_each_run_the_selected_journey(self):
        for host in ("c1", "c2", "c3"):
            client = mock.Mock()
            client.init.return_value = {"hosts": [{"name": host}]}
            client.install.return_value = {"installed": ["orbist"]}
            client.exec.return_value = {"exit_code": 1, "stderr": "loader error"}
            commands = {"orbist": {"options": ["--snapshot"]},
                        "{headless}": {"options": ["--version"]},
                        "{headless} service-unit": {"options": ["--help"]}}
            result, log = self.run_round(client, commands, "--only", "J01", "--strict",
                                         "--container-coordinator", host)
            self.assertEqual(result["container_rotations"], [host])
            self.assertEqual([j["coordinator"] for j in result["journeys"]], [host])
            self.assertIn(f"containers {host} J01", log)

    def test_installed_layout(self):
        for prefix in (["orbist", "--headless"], ["orbist-headless"]):
            client = mock.Mock()
            client.init.return_value = {"hosts": [{"name": "c1"}]}
            client.install.return_value = {"installed": [prefix[0]]}
            client.exec.side_effect = [{"exit_code": 0}, {"exit_code": 1, "stderr": "GLIBC_2.38 not found"}] * 3
            commands = {"orbist": {"options": ["--snapshot"]},
                        "{headless}": {"options": ["--version"]},
                        "{headless} service-unit": {"options": ["--help"]}}
            result, _ = self.run_round(client, commands, "--only", "J01")
            self.assertEqual(len(result["finding_candidates"]), 1)
            self.assertEqual(len(result["journeys"]), 3)
            self.assertEqual(client.exec.call_args_list[1].args[1], [*prefix, "--version"])
            self.assertEqual(result["overall_result"], "infra_error")

    def test_exec_json_failure_streams(self):
        script = Path(__file__).resolve().parents[1] / "scripts" / "run-round"
        runner = runpy.run_path(str(script))
        client = runner["HostsClient"](script.parent / "hosts")
        payload = {"stdout": "OCI runtime exec failed", "stderr": "sudo warning"}
        proc = mock.Mock(returncode=1, stdout=json.dumps(payload), stderr="")
        with mock.patch("subprocess.run", return_value=proc) as run:
            with self.assertRaises(runner["HostCommandError"]) as caught:
                client.exec("c1", ["orbist"])
        self.assertEqual(run.call_count, 2)
        self.assertEqual(caught.exception.failure_class, "infra")
        self.assertEqual(caught.exception.stdout, payload["stdout"])

    def test_headless_linkage(self):
        root = Path(__file__).resolve().parents[1]
        run_step = runpy.run_path(str(root / "scripts/run-round"))["_run_step"]
        journey = json.loads((root / "journeys/J01-install-onboarding.json").read_text())
        self.assertNotIn("--snapshot", json.dumps(journey))
        step = next(s for s in journey["steps"] if s["id"] == "N08-headless-linkage")
        client = mock.Mock()
        for lib in ("libX11", "libxcb-xkb", "libwayland-client", "libxkbcommon", "libc"):
            output = f"\t{lib}.so.1 => /lib/{lib}.so.1\n"
            client.exec.return_value = {"exit_code": 0, "stdout": output}
            result = run_step(client, step, {"coordinator": "c1"}, {}, {})
            self.assertEqual(result["stdout"], output)
            self.assertEqual(result["failure_class"], None if lib == "libc" else "product")
            self.assertEqual(client.exec.call_args.args[:2], ("c1", ["sh", "-c", "ldd ~/.local/bin/orbist"]))

    def test_exec_filters_only_sudo_hostname_warning(self):
        script = Path(__file__).resolve().parents[1] / "scripts/hosts/exec"
        # hosts/exec imports its own lib.py alongside the runner's lib package.
        with mock.patch.dict(sys.modules), mock.patch.object(sys, "path", sys.path.copy()):
            sys.modules.pop("lib", None)
            main = runpy.run_path(str(script))["main"]
        warning = "sudo: unable to resolve host dat-1: Name or service not known"
        error = "sudo: unable to resolve host dat-1: Temporary failure in name resolution"
        res = {"exit_code": 0, "stdout": warning, "stderr": f"first\n{warning}\n{error}"}
        with (
            mock.patch.object(main.__globals__["lib"], "check_sudo", return_value=(True, "")),
            mock.patch.object(main.__globals__["lib"], "run_cmd", return_value=res),
            mock.patch("sys.stdout", new_callable=io.StringIO) as output,
        ):
            main(["c1", "--", "true"])
            payload = json.loads(output.getvalue())
            self.assertEqual(payload["stderr"], f"first\n{error}")
            self.assertEqual(payload["stdout"], warning)

    def test_unresolved_placeholder_fails_as_infra_without_exec(self):
        root = Path(__file__).resolve().parents[1]
        run_step = runpy.run_path(str(root / "scripts/run-round"))["_run_step"]
        client = mock.Mock()
        step = {
            "id": "enroll-worker",
            "action": "exec",
            "host": "worker",
            "command": ["{headless}", "worker", "--join", "{pairing_token}"],
            "expect": {"exit_code": 0},
        }
        res = run_step(client, step, {"coordinator": "c1", "worker": "c3"}, {"journey_id": "J02"}, {})
        self.assertEqual(res["status"], "infra_error")
        self.assertEqual(res["failure_class"], "infra")
        self.assertIn("{pairing_token}", res["reason"])
        client.exec.assert_not_called()

    def test_background_capture_and_teardown_and_expected_nonzero(self):
        root = Path(__file__).resolve().parents[1]
        runner = runpy.run_path(str(root / "scripts/run-round"))
        run_step = runner["_run_step"]
        teardown = runner["_teardown_background"]
        HostCommandError = runner["HostCommandError"]

        client = mock.Mock()
        bg_procs = []
        context = {
            "journey_id": "J02",
            "coordinator": "c1",
            "worker": "c3",
            "coordinator_ip": "172.18.0.2",
            "coordinator_port": "14010",
            "port_base": "14010",
        }
        rot = {"coordinator": "c1", "worker": "c3", "standby": "c2", "witness": "c3"}

        # 1. Background coordinator step captures pairing_token and records real argv
        client.exec.return_value = {
            "exit_code": 0,
            "stdout": "__MDT_BG_PID__=4242\noffer c3 tok_abc123\nlistening 172.18.0.2:14010\n",
            "stderr": "",
        }
        bg_step = {
            "id": "start-coord",
            "action": "exec",
            "host": "coordinator",
            "background": True,
            "ready_regex": "listening ",
            "command": ["{headless}", "coordinator", "--bind", "{coordinator_ip}", "--port", "{coordinator_port}"],
            "capture": {"pairing_token": r"offer {worker} (?P<pairing_token>\S+)"},
            "expect": {"exit_code": 0, "stdout_contains": ["offer {worker} "]},
        }
        res_bg = run_step(client, bg_step, rot, context, {}, bg_procs=bg_procs)
        self.assertEqual(res_bg["status"], "pass")
        self.assertEqual(context["pairing_token"], "tok_abc123")
        self.assertEqual(len(bg_procs), 1)
        self.assertEqual(bg_procs[0]["pid"], 4242)
        # Real argv is recorded in Input context, never the python3 launcher wrapper
        self.assertEqual(
            res_bg["input"]["argv"],
            ["orbist", "--headless", "coordinator", "--bind", "172.18.0.2", "--port", "14010"],
        )

        # 2. Subsequent step substitutes captured {pairing_token} and accepts expected exit_code=1
        client.exec.side_effect = HostCommandError(
            "hosts/exec failed (exit 1): offer already used",
            exit_code=1,
            stderr="offer already used",
            failure_class="product",
        )
        reuse_step = {
            "id": "reject-reuse",
            "action": "exec",
            "host": "standby",
            "command": ["{headless}", "worker", "--join", "{pairing_token}", "--once"],
            "expect": {"exit_code": 1},
        }
        res_reuse = run_step(client, reuse_step, rot, context, {}, bg_procs=bg_procs)
        self.assertEqual(res_reuse["status"], "pass")
        self.assertIn("tok_abc123", res_reuse["input"]["argv"])

        # 3. Teardown kills recorded background process
        client.exec.side_effect = None
        client.exec.return_value = {"exit_code": 0}
        teardown(client, bg_procs)
        kill_call = client.exec.call_args.args
        self.assertEqual(kill_call[0], "c1")
        self.assertIn("4242", kill_call[1][2])

    def test_real_faults_use_supported_endpoint_for_apply_clear_and_teardown(self):
        root = Path(__file__).resolve().parents[1]
        runner = runpy.run_path(str(root / "scripts/run-round"))
        client = mock.Mock()
        client.netfault.return_value = {"ok": True}
        self.assertEqual(runner["_teardown_netfaults"](client, ["thinkbook"]), [])
        client.netfault.assert_not_called()
        for jid in ("J03", "J06", "J08"):
            journey = json.loads(next((root / "journeys").glob(jid + "-*")).read_text())
            for rotation in runner["REAL_ROTATIONS"]:
                client.reset_mock()
                tracked = []
                context = {"coordinator_ip": "10.0.0.1", "worker_ip": "10.0.0.2", "standby_ip": "10.0.0.3"}
                for step in journey["steps"]:
                    if step["action"] == "netfault":
                        runner["_run_step"](client, step, rotation, context, {}, faulted_hosts=tracked)
                self.assertEqual(runner["_teardown_netfaults"](client, tracked), [])
                apply, clear, teardown = client.netfault.call_args_list
                self.assertIn(apply.args[0], ("dat-home", "tophost"))
                self.assertEqual(clear.args, (apply.args[0], ["clear"]))
                self.assertEqual(teardown.args, clear.args)
                if rotation["worker"] == "thinkbook" and jid in ("J03", "J06"):
                    self.assertEqual(apply.args[0], "dat-home")
                    if jid == "J06":
                        self.assertEqual(apply.args[1], ["drop-peer", context["worker_ip"]])

    def test_netfault_drop_peer_journeys_parse_with_ip(self):
        root = Path(__file__).resolve().parents[1]
        run_step = runpy.run_path(str(root / "scripts/run-round"))["_run_step"]
        with mock.patch.dict(sys.modules), mock.patch.object(sys, "path", sys.path.copy()):
            sys.modules.pop("lib", None)
            netfault_parse = runpy.run_path(str(root / "scripts/hosts/netfault"))["parse_args"]

        rot = {"coordinator": "c1", "standby": "c2", "worker": "c3", "witness": "c3"}
        context = {
            "journey_id": "J08",
            "coordinator": "c1",
            "standby": "c2",
            "worker": "c3",
            "witness": "c3",
            "coordinator_ip": "172.18.0.2",
            "standby_ip": "172.18.0.3",
            "worker_ip": "172.18.0.4",
            "witness_ip": "172.18.0.4",
        }

        for jfile, step_id, expected_host, expected_ip in (
            ("journeys/J08-coordinator-failover.json", "partition-coordinator", "c1", "172.18.0.3"),
            ("journeys/J06-fleet-health-stale.json", "drop-worker-network", "c3", "172.18.0.2"),
        ):
            journey = json.loads((root / jfile).read_text(encoding="utf-8"))
            step = next(s for s in journey["steps"] if s["id"] == step_id)
            client = mock.Mock()
            client.netfault.return_value = {"ok": True, "exit_code": 0}
            res = run_step(client, step, rot, context, {})
            self.assertEqual(res["status"], "pass")
            client.netfault.assert_called_once_with(expected_host, ["drop-peer", expected_ip], ttl=600)
            # Verify the emitted hosts/netfault CLI arguments parse cleanly
            parsed = netfault_parse(res["input"]["argv"][1:])
            self.assertEqual(parsed.host, expected_host)
            self.assertEqual(parsed.action, "drop-peer")
            self.assertEqual(parsed.value, expected_ip)

        # Defense-in-depth: even a drop-peer step passing a host name resolves to its IP
        client = mock.Mock()
        client.netfault.return_value = {"ok": True, "exit_code": 0}
        legacy_step = {
            "id": "legacy-drop",
            "action": "netfault",
            "host": "coordinator",
            "description": "legacy host name arg",
            "args": ["drop-peer", "{standby}"],
            "ttl": 300,
        }
        res_legacy = run_step(client, legacy_step, rot, context, {})
        self.assertEqual(res_legacy["status"], "pass")
        client.netfault.assert_called_once_with("c1", ["drop-peer", "172.18.0.3"], ttl=300)

    def test_netfault_teardown_clears_after_failed_journey_and_aborts_on_leftover(self):
        root = Path(__file__).resolve().parents[1]
        sys.path.insert(0, str(root / "scripts"))
        from lib.hosts_client import HostCommandError
        commands = {
            "orbist": {"options": ["--snapshot"]},
            "{headless}": {"options": ["--version"]},
            "{headless} coordinator": {
                "options": ["--node", "--name", "--state", "--bind", "--port", "--offer", "--pin"]
            },
            "{headless} worker": {
                "options": ["--node", "--name", "--state", "--bind", "--port", "--pin", "--join", "--once"]
            },
            "{headless} remote-key": {"options": ["--state"]},
        }

        # Case 1: J03 fails right on block-direct-path; teardown STILL clears faulted host and J04 runs.
        client = mock.Mock()
        client.init.return_value = {
            "hosts": [
                {"name": "c1", "lan_ip": "172.18.0.2"},
                {"name": "c2", "lan_ip": "172.18.0.3"},
                {"name": "c3", "lan_ip": "172.18.0.4"},
            ]
        }
        client.install.return_value = {"installed": ["orbist"]}
        client.serve_release.return_value = {"manifest_url": "https://example/manifest.json"}
        client.collect_logs.return_value = {"exit_code": 0, "ok": True}

        def exec_ok(host, argv, timeout=None):
            joined = " ".join(argv)
            if "remote-key" in joined:
                return {"exit_code": 0, "stdout": "A" * 40 + "\n", "stderr": ""}
            if "python3 -c" in joined:
                return {
                    "exit_code": 0,
                    "stdout": "__MDT_BG_PID__=101\noffer c3 tok_1\noffer c1 tok_2\noffer c2 tok_3\nlistening 172.18.0.2:14000\n",
                    "stderr": "",
                }
            if "kill -TERM" in joined:
                return {"exit_code": 0, "stdout": "", "stderr": ""}
            return {"exit_code": 0, "stdout": "enrolled\n", "stderr": ""}

        client.exec.side_effect = exec_ok

        def netfault_fail_apply_then_clear(host, args, ttl=600):
            if args == ["clear"]:
                return {"ok": True, "verified_clean": True}
            raise HostCommandError("apply failed", exit_code=1, stderr="boom", failure_class="infra")

        client.netfault.side_effect = netfault_fail_apply_then_clear
        result, _ = self.run_round(client, commands, "--only", "J03,J04")
        clear_calls = [c for c in client.netfault.call_args_list if c.args[1] == ["clear"]]
        self.assertGreaterEqual(len(clear_calls), 3)
        self.assertTrue(any(j["id"] == "J04" for j in result["journeys"]))

        # Case 2: Leftover fault on clear -> infra_error for the round and aborts before J04 / next rotation.
        client2 = mock.Mock()
        client2.init.return_value = client.init.return_value
        client2.install.return_value = {"installed": ["orbist"]}
        client2.serve_release.return_value = {"manifest_url": "https://example/manifest.json"}
        client2.collect_logs.return_value = {"exit_code": 0, "ok": True}
        client2.exec.side_effect = exec_ok

        def netfault_leftover(host, args, ttl=600):
            if args == ["clear"]:
                raise HostCommandError(
                    "leftover netfault residue on c3: nft:inet/orbist_test",
                    exit_code=1,
                    stderr="leftover netfault residue on c3: nft:inet/orbist_test",
                    failure_class="infra",
                )
            return {"ok": True}

        client2.netfault.side_effect = netfault_leftover
        result2, _ = self.run_round(client2, commands, "--only", "J03,J04")
        self.assertEqual(result2["overall_result"], "infra_error")
        self.assertEqual([j["id"] for j in result2["journeys"]], ["J03"])
        self.assertEqual(result2["journeys"][0]["status"], "infra_error")
        self.assertEqual(result2["journeys"][0]["steps"][-1]["step_id"], "teardown-netfault")

    def test_j05_mock_half_runs_on_containers_once_with_strict_exit(self):
        commands = {
            "orbist": {"options": ["--snapshot"]},
            "{headless} coordinator": {
                "options": ["--node", "--name", "--state", "--bind", "--port", "--offer", "--pin"]
            },
            "{headless} worker": {
                "options": ["--node", "--name", "--state", "--bind", "--port", "--pin", "--join", "--once"]
            },
            "{headless} remote-key": {"options": ["--state"]},
        }
        client = mock.Mock()
        client.init.return_value = {
            "hosts": [
                {"name": "c1", "lan_ip": "172.18.0.2"},
                {"name": "c2", "lan_ip": "172.18.0.3"},
                {"name": "c3", "lan_ip": "172.18.0.4"},
            ]
        }
        client.install.return_value = {"installed": ["orbist"]}
        client.serve_release.return_value = {"manifest_url": "file:///release/update-manifest.json"}
        client.collect_logs.return_value = {"exit_code": 0, "ok": True}

        def exec_ok(host, argv, timeout=None):
            joined = " ".join(argv)
            if "remote-key" in joined:
                return {"exit_code": 0, "stdout": "A" * 40 + "\n", "stderr": ""}
            if "python3 -c" in joined:
                return {
                    "exit_code": 0,
                    "stdout": "__MDT_BG_PID__=101\noffer c3 tok_1\nlistening 172.18.0.2:14000\n",
                    "stderr": "",
                }
            return {"exit_code": 0, "stdout": "enrolled\n", "stderr": ""}

        client.exec.side_effect = exec_ok
        result, _ = self.run_round(
            client, commands, "--only", "J05", "--rotations", "1", "--strict", expected_exit=0
        )
        journey, = result["journeys"]
        self.assertEqual((journey["id"], journey["status"], journey["coordinator"]), ("J05", "pass", "c1"))
        self.assertNotIn("real-sso-and-cli-login", [s["step_id"] for s in journey["steps"]])
        self.assertEqual(result["overall_result"], "pass")

    def test_j08_and_j09_start_standby_and_witness_before_coordinator(self):
        root = Path(__file__).resolve().parents[1]
        j08 = json.loads((root / "journeys/J08-coordinator-failover.json").read_text(encoding="utf-8"))
        j08_ids = [s["id"] for s in j08["steps"]]
        self.assertLess(j08_ids.index("start-standby"), j08_ids.index("start-coordinator"))
        self.assertLess(j08_ids.index("start-witness"), j08_ids.index("start-coordinator"))
        for sid in ("start-standby", "start-witness"):
            step = next(s for s in j08["steps"] if s["id"] == sid)
            self.assertEqual(step["ready_regex"], "listening ")
            self.assertEqual(step["expect"]["stdout_contains"], ["listening "])

        j09 = json.loads((root / "journeys/J09-checkpoints-recovery.json").read_text(encoding="utf-8"))
        j09_ids = [s["id"] for s in j09["steps"]]
        self.assertLess(j09_ids.index("start-standby"), j09_ids.index("start-coordinator"))
        j09_standby = next(s for s in j09["steps"] if s["id"] == "start-standby")
        self.assertEqual(j09_standby["ready_regex"], "listening ")
        self.assertEqual(j09_standby["expect"]["stdout_contains"], ["listening "])

    def test_j01b_installs_local_release_without_python(self):
        commands = {
            "orbist": {"options": ["--snapshot", "--version"]},
            "{headless}": {"options": ["--version"]},
            "{headless} service-unit": {"options": ["--help"]},
        }
        client = mock.Mock()
        client.init.return_value = {"hosts": [{"name": "c1"}, {"name": "c2"}, {"name": "c3"}]}
        client.serve_release.return_value = {"manifest_url": "https://example/manifest.json"}
        client.collect_logs.return_value = {"exit_code": 0, "ok": True}

        client.install.return_value = {"installed": ["orbist"]}
        client.exec.return_value = {"exit_code": 0, "stdout": "orbist 0.1.0\n\tlibc.so.6 => /lib/libc.so.6\n", "stderr": ""}

        result, _ = self.run_round(client, commands, "--only", "J01b,J01", expected_exit=0)
        # J01 still ran and passed across all 3 rotations
        j01_runs = [j for j in result["journeys"] if j["id"] == "J01"]
        self.assertEqual(len(j01_runs), 3)
        self.assertTrue(all(j["status"] == "pass" for j in j01_runs))
        stock = next(j for j in result["journeys"] if j["id"] == "J01b")
        self.assertEqual(stock["status"], "pass", stock)
        for host in ("s1", "s2"):
            client.install.assert_any_call(host, "https://example/manifest.json", scp_dir=None)
        self.assertFalse(result.get("finding_candidates"))

    def test_build_release_discovers_and_builds_headless_or_skips_with_note(self):
        script = Path(__file__).resolve().parents[1] / "scripts" / "run-round"
        runner = runpy.run_path(str(script))
        build_release = runner["_build_release"]
        headless_package = runner["headless_package"]

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text('[workspace]\nmembers=["crates/*"]\n')
            (root / "crates/headless/src").mkdir(parents=True)
            (root / "crates/headless/Cargo.toml").write_text('[package]\nname="orbist-headless"\n')

            # Library-only (no src/main.rs) -> predates standalone headless binary
            self.assertIsNone(headless_package(root))
            with (
                mock.patch("shutil.which", return_value="heavy"),
                mock.patch("subprocess.run") as run_mock,
                mock.patch("sys.stderr", new_callable=io.StringIO) as err,
            ):
                build_release(root, snapshot=False)
            self.assertEqual(run_mock.call_count, 1)
            self.assertIn("Skipping headless build", err.getvalue())

            # With src/main.rs -> discovered and built via -p orbist-headless
            (root / "crates/headless/src/main.rs").write_text("fn main() {}\n")
            self.assertEqual(headless_package(root), "orbist-headless")
            with (
                mock.patch("shutil.which", return_value="heavy"),
                mock.patch("subprocess.run") as run_mock,
                mock.patch("sys.stderr", new_callable=io.StringIO) as err,
            ):
                build_release(root, snapshot=False)
            self.assertEqual(run_mock.call_count, 2)
            self.assertEqual(
                run_mock.call_args_list[1].args[0],
                ["heavy", "cargo", "build", "--release", "-p", "orbist-headless"],
            )

    def test_j12_records_actual_thinkbook_host_even_when_real_rotation_coordinator_is_tophost(self):
        script = Path(__file__).resolve().parents[1] / "scripts" / "run-round"
        runner = runpy.run_path(str(script))
        main = runner["main"]
        from lib.reporting import build_round_body

        client = mock.Mock()
        client.init.return_value = {
            "hosts": [
                {"name": "thinkbook", "lan_ip": "100.64.0.1"},
                {"name": "tophost", "lan_ip": "100.64.0.2"},
                {"name": "dat-home", "lan_ip": "100.64.0.3"},
            ]
        }
        client.serve_release.return_value = {"manifest_url": "https://example/update-manifest.json"}
        client.install.return_value = {"installed": ["orbist"]}
        client.collect_logs.return_value = {"exit_code": 0, "ok": True}

        def fake_exec(host, argv, timeout=None):
            for arg in argv:
                if str(arg).endswith(".png"):
                    Path(arg).write_bytes(b"\x89PNG\r\n\x1a\n" + bytes(4) + b"IEND" + bytes(4))
            return {"exit_code": 0, "stdout": "orbist 0.1.0\n\tlibc.so.6 => /lib/libc.so.6\n", "stderr": ""}

        client.exec.side_effect = fake_exec
        commands = {
            "orbist": {"options": ["--snapshot", "--version"]},
            "{headless}": {"options": ["--version"]},
            "{headless} service-unit": {"options": ["--help"]},
        }
        readiness = {
            "commands": commands, "can_proceed": True, "status": "ready",
            "missing_cases": [], "missing_binaries": [],
        }
        tophost_rot = {
            "topology": "b",
            "coordinator": "tophost",
            "standby": "thinkbook",
            "worker": "dat-home",
            "witness": "dat-home",
        }
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            snap_bin = root / "target/snapshot/release/orbist"
            snap_bin.parent.mkdir(parents=True)
            snap_bin.write_text("#!/bin/sh\n")
            with (
                mock.patch.dict(
                    main.__globals__,
                    STATE_DIR=root,
                    _open_pr=mock.Mock(return_value=None),
                    _next_real_rotation=mock.Mock(return_value=tophost_rot),
                    HostsClient=mock.Mock(return_value=client),
                    evaluate_readiness=mock.Mock(return_value=readiness),
                    _git_sha=mock.Mock(return_value="abc1234"),
                ),
                mock.patch("sys.stderr", new_callable=io.StringIO),
                mock.patch("sys.stdout", new_callable=io.StringIO) as output,
            ):
                rc = main(["--branch", "main", "--source", str(root), "--tier", "real", "--only", "J01,J12"])
            self.assertEqual(rc, 0)
            round_data = json.loads(Path(json.loads(output.getvalue())["round_json"]).read_text())

        by_id = {j["id"]: j for j in round_data["journeys"]}
        self.assertEqual(by_id["J01"]["coordinator"], "tophost")
        self.assertEqual(by_id["J12"]["coordinator"], "thinkbook")
        self.assertTrue(all(s["input"]["coordinator"] == "thinkbook" for s in by_id["J12"]["steps"]))

        body = build_round_body(round_data, canaries=[])
        self.assertIn("J12 Desktop UI/UX walk", body)
        self.assertIn("thinkbook: pass", body)
        self.assertNotIn("J12 Desktop UI/UX walk (GPUI stage, keyboard, cards, rails, Devices) · I02, N01 · real (tophost)", body)
