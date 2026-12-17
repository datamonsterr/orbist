import contextlib
import io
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
            "ORBIST_CLAUDE_ENV": "test", "ORBIST_RELAY": "https://example.invalid",
            "ORBIST_COORDINATOR_TOKEN": "a"*64,
        }), patch.object(session.sp, "Popen") as spawn, patch.object(
            session.urllib.request, "build_opener") as opener, contextlib.redirect_stdout(io.StringIO()) as output:
            state = Path(directory) / "state"
            proc = spawn.return_value.__enter__.return_value
            proc.stdout = ['{"session_id":"session_abcdef123","token":"subscription-sentinel"}']
            proc.wait.return_value = 0
            session.turn(session.Claude(), state, "work")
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
