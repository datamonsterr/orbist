"""Round execution, installed layouts and infrastructure failures."""

import io
import json
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest import mock


class RoundTests(unittest.TestCase):
    def test_shared_first_failure(self):
        script = Path(__file__).resolve().parents[1] / "scripts" / "run-round"
        common = runpy.run_path(str(script))["_common_first_failure"]
        first = {"action": "exec", "step_id": "launch", "status": "fail"}
        failed = {"status": "fail", "steps": [first]}
        self.assertTrue(common([failed, failed]))
        self.assertFalse(common([failed, {"status": "pass", "steps": [first]}]))
        self.assertFalse(common([failed, {**failed, "steps": [first, first]}]))


    def run_round(self, client, commands, *args):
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
            self.assertEqual(main(["--branch", "test", "--source", tmp, "--tier", "containers", *args]), 1)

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
