"""Tier setup failures are infrastructure failures, regardless of command output."""

import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest import mock


class SetupTests(unittest.TestCase):
    def test_setup_command_failure_is_infra(self) -> None:
        script = Path(__file__).resolve().parents[1] / "scripts" / "run-round"
        main = runpy.run_path(str(script))["main"]
        client = mock.Mock()
        client.reset.side_effect = main.__globals__["HostCommandError"](
            "reset failed", exit_code=1, failure_class="product"
        )
        readiness = {
            "commands": {}, "can_proceed": True, "status": "ready",
            "missing_cases": [], "missing_binaries": [],
        }
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.dict(main.__globals__, STATE_DIR=Path(tmp),
                            HostsClient=mock.Mock(return_value=client),
                            evaluate_readiness=mock.Mock(return_value=readiness),
                            _git_sha=mock.Mock(return_value="abc")),
            mock.patch("sys.stderr", new_callable=io.StringIO) as log,
            mock.patch("sys.stdout", new_callable=io.StringIO) as output,
        ):
            self.assertEqual(main(["--branch", "test", "--source", tmp, "--tier", "containers"]), 1)
            self.assertIn("setup failed (infra)", log.getvalue())
            result = json.loads(Path(json.loads(output.getvalue())["round_json"]).read_text())
            self.assertEqual(result["overall_result"], "infra_error")
            self.assertTrue(result["journeys"])
            for journey in result["journeys"]:
                self.assertEqual(journey["status"], "infra_error")
                self.assertEqual(journey["failure_class"], "infra")
