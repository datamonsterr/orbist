"""Round 16 regression coverage and offline evidence publication."""

import base64
import json
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from lib.capture_metadata import mark_window
from lib import evidence, reporting

FIXTURE = ROOT / "tests/fixtures/round_20261215T120249Z.json"
RUN = runpy.run_path(str(ROOT / "scripts/run-round"))


class EvidenceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.data = json.loads(FIXTURE.read_text())
        self.step = self.data["journeys"][0]["steps"][0]

    def test_step(self):
        context = {"journey_id": "J02", "host_os": "linux/x86_64",
                   "evidence_dir": str(self.root / "evidence"), "canary": "sentinel"}
        client = mock.Mock()
        step = {"id": "version", "action": "exec",
                "command": ["env", "FOO=hidden", "orbist", "{host_os}", "--token", "confidential"],
                "expect": {"exit_code": 0, "stdout_contains": ["first"],
                           "stderr_not_contains": ["{canary}", "fine"]}}
        client.exec.return_value = {"stdout": "first\n" + "next\n" * 70,
                                    "stderr": "sentinel hidden confidential password=shhh"}
        result = RUN["_run_step"](client, step, {"coordinator": "c1"}, context, {})
        self.assertEqual(result["status"], "fail")
        self.assertEqual(result["input"]["argv"][3], "linux/x86_64")
        self.assertIn("FOO", result["input"]["env_keys"])
        self.assertEqual(result["input"]["timeout_seconds"], 120)
        self.assertEqual(result["output"]["stdout_tail"], "next\n" * 60)
        self.assertEqual([c["ok"] for c in result["output"]["assertions"]], [True, True, False, True])
        log = (self.root / result["artifacts"][0]).read_text()
        self.assertIn("first", log)
        self.assertNotRegex(json.dumps(result) + log, "confidential|sentinel|hidden|shhh")

    def test_host_error(self):
        client = mock.Mock()
        client.exec.side_effect = RUN["HostCommandError"]("oops", exit_code=127, stderr="libxcb")
        result = RUN["_run_step"](client, {"id": "s", "action": "exec", "command": ["orbist"]},
                                  {"coordinator": "c2"}, {}, {})
        self.assertEqual(result["output"]["exit_code"], 127)
        self.assertFalse(result["output"]["assertions"][0]["ok"])
        self.assertEqual(result["input"]["argv"], ["orbist"])

    def test_check_pr(self):
        with mock.patch("subprocess.run", return_value=mock.Mock(stdout='[{"number":42}]')) as run:
            self.assertEqual(RUN["_open_pr"]("topic"), 42)
            self.assertIn("topic", run.call_args.args[0])
            run.return_value.stdout = "[]"
            self.assertIsNone(RUN["_open_pr"]("topic"))

    def test_real_round(self):
        plan = json.loads(subprocess.check_output([
            sys.executable, "-B", ROOT / "scripts/report", "--round-json", FIXTURE,
            "--dry-run", "--no-publish", "--repo", "owner/repo"]))
        body = plan["round_issue"]["create_payload"]["body"]
        failed, rest = body.split("### Blocked / infra")
        passed = rest.split("### Passed")[1]
        self.assertIn("### Failed", failed)
        self.assertIn("exit 127", failed)
        self.assertIn("libxcb", failed)
        self.assertIn("<details>", passed)
        self.assertIn("Installed /home", passed)
        self.assertEqual(len(plan["findings"]), 2)
        for text in [failed, passed, *(f["create_payload"]["body"] for f in plan["findings"])]:
            self.assertIn("Input context", text)
            self.assertIn("Output evidence", text)
        bug_body = plan["findings"][0]["create_payload"]["body"]
        input_section = bug_body.split("### Input context")[1].split("### Repro")[0]
        output_section = bug_body.split("### Output evidence")[1].split("### Root cause")[0]
        self.assertIn("host=c1", input_section)
        self.assertIn("GLIBC_2.38", output_section)
        self.assertIn("exit 127", output_section)

    def test_no_publish_drops_cached_image_links(self):
        items = [{"links": ["![desktop](x.png?raw=true)", "[x.png](x.png)", "[log](x.log)"]}
                 for _ in range(3)]
        evidence.discard_image_links({"journeys": [{"steps": items[:1]}],
                                      "explorer_runs": items[1:2], "findings": items[2:]})
        self.assertEqual([item["links"] for item in items], [["[log](x.log)"]] * 3)

    def test_explorer_findings_merge_into_report_with_transcripts(self):
        remote = self.root / "bare"
        subprocess.run(["git", "init", "-q", "--bare", remote], check=True)
        exp_pass = self.root / "explore" / "install-all"
        exp_fail = self.root / "explore" / "revoke-rejoin"
        exp_pass.mkdir(parents=True)
        exp_fail.mkdir(parents=True)
        (exp_pass / "transcript.jsonl").write_text('{"cmd":"orbist --help","out":"ok"}\n')
        (exp_fail / "transcript.jsonl").write_text('{"cmd":"orbist revoke","token":"secret123"}\n')
        (exp_fail / "state.png").write_bytes(base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRz0AAAAASUVORK5CYII="))
        mark_window(exp_fail / "state.png")
        self.data["pr_number"] = 42
        self.data["explorer"] = [
            {
                "goal": "install-all",
                "status": "pass",
                "hosts": ["thinkbook", "tophost"],
                "steps_taken": 4,
                "time_to_goal_s": 31.2,
                "transcript": "explore/install-all/transcript.jsonl",
                "friction": [],
            },
            {
                "goal": "revoke-rejoin",
                "status": "fail",
                "hosts": ["thinkbook", "dat-home"],
                "steps_taken": 7,
                "time_to_goal_s": 88.5,
                "transcript": "explore/revoke-rejoin/transcript.jsonl",
                "artifacts": ["explore/revoke-rejoin/state.png"],
                "friction": [
                    {
                        "kind": "ux",
                        "severity": "high",
                        "title": "Rejoin command unclear after revoke",
                        "what_happened": "User could not find rejoin flow in --help",
                        "expected": "docs/product.md N05 documents rejoin",
                        "evidence_refs": ["explore/revoke-rejoin/transcript.jsonl"],
                    }
                ],
            },
        ]
        self.data["findings"].append({
            "kind": "ux",
            "case": "N05",
            "goal": "revoke-rejoin",
            "title": "Rejoin command unclear after revoke",
            "what_happened": "User could not find rejoin flow in --help",
            "expected": "docs/product.md N05 documents rejoin",
            "evidence_refs": [
                "explore/revoke-rejoin/transcript.jsonl",
                "explore/revoke-rejoin/state.png",
            ],
            "failure_class": "product",
        })
        evidence.publish(self.data, self.root, "owner/repo", self.root / "state", remote=remote)
        plan = reporting.build_report_plan(self.data, repo="owner/repo")
        body = plan["round_issue"]["create_payload"]["body"]
        failed_sec, rest = body.split("### Blocked / infra")
        passed_sec = rest.split("### Passed")[1]
        self.assertIn("Explorer: revoke-rejoin", failed_sec)
        self.assertIn("transcript.jsonl", failed_sec)
        self.assertIn("state.png?raw=true", failed_sec)
        self.assertIn("Explorer: install-all", passed_sec)
        self.assertIn("<details><summary>Explorer: install-all", passed_sec)
        self.assertIn("transcript.jsonl", passed_sec)
        ux_body = plan["findings"][-1]["create_payload"]["body"]
        self.assertIn("goal=revoke-rejoin", ux_body)
        self.assertIn("state.png?raw=true", ux_body)
        self.assertIn("explorer:revoke-rejoin", plan["pr_comment"]["payload"]["body"])
        published = subprocess.check_output([
            "git", "-C", remote, "show",
            f"mdt-evidence:rounds/{self.data['round_id']}/explore/revoke-rejoin/transcript.jsonl",
        ])
        self.assertNotIn(b"secret123", published)

    def test_long_bodies_preserve_links(self):
        link = "[log](https://example.org/log)"
        failing_step = self.data["journeys"][0]["steps"][1]
        failing_step.update(links=[link], output={"stdout_tail": "a" * 100000})
        self.data["findings"][0]["evidence"] = ["x" * 100000]
        plan = reporting.build_report_plan(self.data, repo="a/b")
        for action in [plan["round_issue"], plan["findings"][0]]:
            body = action["create_payload"]["body"]
            self.assertLessEqual(len(body), 65536)
            self.assertIn(link, body)
        self.assertIsNotNone(reporting.extract_fingerprint(body))

    def test_bug_issue_only_includes_referenced_or_failing_steps_and_real_argv(self):
        journey = self.data["journeys"][0]
        journey["steps"][1]["input"] = {"argv": ["orbist", "--headless", "--version"], "host": "c1"}
        finding = self.data["findings"][0]

        # Default (no evidence_steps): only failing step is shown, not passing install step.
        body_default, _ = reporting.build_finding_body(finding, [], [journey])
        self.assertIn("verify-installed-binary", body_default)
        self.assertNotIn("install-coordinator", body_default)
        self.assertIn("orbist --headless --version", body_default)
        self.assertNotIn("```sh\nexec\n```", body_default)

        # Explicit evidence_steps: only the listed steps are shown.
        finding_explicit = dict(finding, evidence_steps=["install-coordinator"])
        body_explicit, _ = reporting.build_finding_body(finding_explicit, [], [journey])
        self.assertIn("install-coordinator", body_explicit)
        self.assertNotIn("verify-installed-binary", body_explicit)

        # Missing argv on exec step never renders literal `exec`.
        legacy_step = {"step_id": "legacy", "host": "c1", "action": "exec", "status": "fail"}
        lines = "\n".join(reporting._step_input_lines(legacy_step, journey))
        self.assertNotIn("```sh\nexec\n```", lines)
        self.assertIn("(command not recorded)", lines)

    def test_publish_isolated_branch(self):
        remote = self.root / "bare"
        subprocess.run(["git", "init", "-q", "--bare", remote], check=True)
        directory = self.root / "evidence"
        directory.mkdir()
        (directory / "full.log").write_text('{"token": "sensitive value"}')
        (directory / "escape.log").symlink_to(FIXTURE)
        (directory / "large.log").write_bytes(b"x" * (evidence.MAX_FILE + 1))
        (directory / "view.png").write_bytes(base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRz0AAAAASUVORK5CYII="))
        image = directory / "view.png"
        self.assertIsNone(evidence._sanitize(image, []))
        mark_window(image)
        image.write_bytes(image.read_bytes() + b"changed")
        self.assertIsNone(evidence._sanitize(image, []))
        image.write_bytes(image.read_bytes()[:-7])
        self.step["artifacts"] = [f"evidence/{p.name}" for p in directory.iterdir()] + ["../escape.txt"]
        for rid in ["first", "second"]:
            self.data["round_id"] = rid
            evidence.publish(self.data, self.root, "owner/repo", self.root / "state", remote=remote)
        links = " ".join(self.step["links"])
        self.assertIn("/blob/mdt-evidence/rounds/second/J01/install-coordinator/c1-view.png?raw=true", links)
        self.assertNotRegex(links, "large|escape")
        for rid in ["first", "second"]:
            log = subprocess.check_output(["git", "-C", remote, "show",
                f"mdt-evidence:rounds/{rid}/J01/install-coordinator/c1-full.log"])
            self.assertNotIn(b"sensitive", log)
