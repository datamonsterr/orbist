import contextlib
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import session
import setup


class Session(unittest.TestCase):
    def test_subscription_credentials_never_cross_adapter(self):
        secret = "subscription-sentinel"
        key = "session_abcdef123"
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, {
            "CLAUDE_CODE_OAUTH_TOKEN": secret, "OPENAI_API_KEY": secret,
            "ORBIST_RELAY": "https://example.invalid",
            "ORBIST_COORDINATOR_TOKEN": "a"*64,
        }), patch.object(session.sp, "Popen") as spawn, patch.object(
            session.urllib.request, "build_opener") as opener, contextlib.redirect_stdout(io.StringIO()) as output:
            state = Path(directory) / "state"
            proc = spawn.return_value.__enter__.return_value
            proc.stdout = ['{"session_id":"session_abcdef123","token":"subscription-sentinel"}']
            proc.wait.return_value = 0
            session.turn(session.Claude(), state, "work")
            args = spawn.call_args.args[0]
            self.assertEqual(args[:2], ["claude", "--cloud"])
            self.assertEqual(args[3:], ["--output-format", "json"])
            session.turn(session.Claude(), state, "next")
            self.assertEqual(spawn.call_args.args[0], ["claude","-p","next","--cloud",key,"--output-format","json"])
            self.assertEqual(state.read_text(), key)
            opener.return_value.open.return_value.__enter__.return_value.read.return_value = b"[]"
            session.collect()
            req = opener.return_value.open.call_args.args[0]
            self.assertNotIn(secret, str((spawn.call_args_list, output.getvalue(), req.headers, req.data)))

    def test_blocked_resume(self):
        key = "12345678-1234-1234-1234-123456789abc"
        with tempfile.TemporaryDirectory() as directory, patch.object(session.sp, "Popen") as spawn, contextlib.redirect_stdout(io.StringIO()) as output:
            proc = spawn.return_value.__enter__.return_value
            proc.stdout = ['{"type":"thread.started","thread_id":"'+key+'"}', '{"type":"item.completed"}']
            proc.wait.return_value = 1
            state = Path(directory) / "id"
            session.turn(session.Codex(), state, "work")
            self.assertIn("item completed", output.getvalue())
            self.assertIn("Blocked", output.getvalue())
            session.turn(session.Codex(), state, "yes")
            self.assertEqual(spawn.call_args.args[0], ["codex","exec","--cloud","--json","resume",key,"--","yes"])

    def test_device_before_ack(self):
        with patch.object(session, "relay", side_effect=[[{"id":1,"name":"post_result","value":"feature"}],{}]) as relay, patch.object(session, "git", return_value="abc") as git:
            session.collect()
            self.assertIn("--check", git.call_args.args)
            relay.assert_called_with("ack", {"id":1})

    def test_gate(self):
        with patch.object(session, "relay", return_value={"allow":False}), self.assertRaises(SystemExit) as exit:
            setup.hook(True)
        self.assertEqual(exit.exception.code, 2)

    def test_setup_and_hooks(self):
        with tempfile.TemporaryDirectory() as repo, contextlib.chdir(repo), patch.dict(
            os.environ, AGENT_HOME_BOOTSTRAP="/trusted/bootstrap", ORBIST_SESSION_TOKEN="a"*64
        ), patch.object(setup.subprocess, "run") as run, patch.object(session, "relay") as relay:
            setup.install()
            run.assert_called_once_with(["bash", "/trusted/bootstrap"], check=True)
            mcp = Path(".mcp.json").read_text()
            self.assertNotIn("a"*64, mcp)
            self.assertIn("ORBIST_SESSION_TOKEN", mcp)
            hooks = json.loads(Path(".claude/settings.json").read_text())["hooks"]
            self.assertEqual(set(hooks), {"PreToolUse", "PostToolUse"})
            setup.hook(False)
            self.assertEqual(relay.call_args.args[1]["params"]["name"], "report_progress")
            relay.side_effect = OSError("offline")
            with self.assertRaises(SystemExit) as exit:
                setup.hook(True)
            self.assertEqual(exit.exception.code, 2)

    def test_retain_result_when_device_check_fails(self):
        with patch.object(session, "relay", return_value=[
            {"id":1,"name":"post_result","value":"feature"}
        ]) as relay, patch.object(session, "git", side_effect=OSError()):
            with self.assertRaises(OSError):
                session.collect()
            relay.assert_called_once_with("read", {})

    def test_old_codex_cannot_fall_back_to_local(self):
        with patch.dict(os.environ, ORBIST_CLOUD_REPO=str(Path.cwd())), patch.object(
            session.sys, "argv", ["session.py","Codex"]
        ), patch.object(session.sys, "stdin", io.StringIO("work")), patch.object(
            session, "git", return_value="https://github.com/example/example"
        ), patch.object(session.sp, "check_output", return_value="--json --remote"), patch.object(
            session, "turn"
        ) as turn, self.assertRaises(ValueError):
            try:
                session.main()
            finally:
                turn.assert_not_called()


if __name__ == "__main__":
    unittest.main(verbosity=2)
