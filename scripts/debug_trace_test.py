"""Focused tests for scripts/debug-trace."""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

CLI = Path(__file__).with_name("debug-trace")
TRACE_A = "0123456789abcdef0123456789abcdef"
TRACE_B = "fedcba9876543210fedcba9876543210"


def make_row(
    trace_id: str,
    seq: int,
    elapsed_ms: int,
    event: str,
    fields: dict | None = None,
    ts_ms: int | None = None,
) -> str:
    return json.dumps(
        {
            "trace_id": trace_id,
            "seq": seq,
            "ts_ms": 1700000000000 + elapsed_ms if ts_ms is None else ts_ms,
            "elapsed_ms": elapsed_ms,
            "event": event,
            "fields": {} if fields is None else fields,
        }
    )


class DebugTraceTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.trace_dir = Path(self.temp.name) / "traces"
        self.trace_dir.mkdir()
        self.env = dict(os.environ, ORBIST_TRACE_DIR=str(self.trace_dir))

    def run_cli(self, *args: str, env: dict[str, str] | None = None):
        return subprocess.run(
            [str(CLI), *args],
            env=self.env if env is None else env,
            capture_output=True,
            text=True,
            check=False,
        )

    def test_timeline_and_triage_summary(self):
        trace_file = self.trace_dir / f"{TRACE_A}.jsonl"
        trace_file.write_text(
            "\n".join(
                [
                    make_row(TRACE_A, 1, 0, "session.start", {"mode": "desktop"}),
                    make_row(TRACE_A, 2, 150, "net.retry", {"attempt": 1}),
                    make_row(TRACE_A, 3, 1500, "rpc.failed", {"error": "timeout"}),
                    make_row(TRACE_A, 4, 1600, "session.cancelled", {"reason": "user"}),
                ]
            )
            + "\n",
            encoding="utf-8",
        )

        res = self.run_cli(TRACE_A)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("session.start", res.stdout)
        self.assertIn('mode="desktop"', res.stdout)
        self.assertIn("[WARN]", res.stdout)
        self.assertIn("[ERROR TIME_GAP(+1.350s)]", res.stdout)
        self.assertIn("[INTERRUPT]", res.stdout)
        self.assertIn("rows=4/4 duration=1.600s", res.stdout)
        self.assertIn("slowest_step=+1.350s at #3 (rpc.failed)", res.stdout)
        self.assertIn("errors=1, warnings=1, interruptions=1, time_gaps=1", res.stdout)

    def test_jsonl_output(self):
        trace_file = self.trace_dir / f"{TRACE_A}.jsonl"
        trace_file.write_text(
            "\n".join(
                [
                    make_row(TRACE_A, 1, 0, "boot", {"ok": True}),
                    make_row(TRACE_A, 3, 2000, "boom.error", {"code": 500}),
                ]
            )
            + "\n",
            encoding="utf-8",
        )

        res = self.run_cli("--jsonl", TRACE_A)
        self.assertEqual(res.returncode, 0, res.stderr)
        rows = [json.loads(line) for line in res.stdout.splitlines()]
        self.assertEqual(len(rows), 3)
        self.assertEqual(rows[0]["kind"], "event")
        self.assertEqual(rows[1]["tags"], ["ERROR"])
        self.assertTrue(any(a.startswith("SEQ_GAP") for a in rows[1]["anomalies"]))
        self.assertTrue(any(a.startswith("TIME_GAP") for a in rows[1]["anomalies"]))
        self.assertEqual(rows[2]["kind"], "summary")
        self.assertEqual(rows[2]["seq_gaps"], 1)
        self.assertEqual(rows[2]["time_gaps"], 1)
        self.assertEqual(rows[2]["errors"], 1)

    def test_list_skips_invalid_and_symlinks(self):
        (self.trace_dir / f"{TRACE_A}.jsonl").write_text(
            make_row(TRACE_A, 1, 0, "a") + "\n", encoding="utf-8"
        )
        (self.trace_dir / "not-a-trace.jsonl").write_text("{}\n", encoding="utf-8")
        outside = Path(self.temp.name) / "outside.jsonl"
        outside.write_text(make_row(TRACE_B, 1, 0, "b") + "\n", encoding="utf-8")
        (self.trace_dir / f"{TRACE_B}.jsonl").symlink_to(outside)

        res = self.run_cli("--list", "--jsonl")
        self.assertEqual(res.returncode, 0, res.stderr)
        items = [json.loads(line) for line in res.stdout.splitlines()]
        self.assertEqual([i["trace_id"] for i in items], [TRACE_A])

    def test_rejects_invalid_trace_ids(self):
        for bad in (
            TRACE_A.upper(),
            "short",
            "g" * 32,
            "../" + TRACE_A,
            TRACE_A + "0",
        ):
            with self.subTest(bad=bad):
                res = self.run_cli(bad)
                self.assertEqual(res.returncode, 2)
                self.assertIn("invalid trace ID", res.stderr)

    def test_unknown_trace_id(self):
        res = self.run_cli(TRACE_A)
        self.assertEqual(res.returncode, 1)
        self.assertIn("unknown trace ID", res.stderr)

    def test_corrupt_partial_live_and_mismatched_rows(self):
        trace_file = self.trace_dir / f"{TRACE_A}.jsonl"
        trace_file.write_text(
            "\n".join(
                [
                    make_row(TRACE_A, 1, 0, "start"),
                    "{not valid json}",
                    make_row(TRACE_B, 2, 10, "wrong.trace"),
                    make_row(TRACE_A, 2, 20, "dup.seq"),
                ]
            )
            + '\n{"trace_id":"' + TRACE_A + '","seq":3,"partial',
            encoding="utf-8",
        )

        res = self.run_cli(TRACE_A)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("[CORRUPT]", res.stdout)
        self.assertIn(f"TRACE_MISMATCH({TRACE_B})", res.stdout)
        self.assertIn("SEQ_ORDER(2->2)", res.stdout)
        self.assertIn("[PARTIAL_LIVE]", res.stdout)
        self.assertIn("mismatched_trace=1", res.stdout)
        self.assertIn("partial_live_rows=1", res.stdout)
        self.assertIn("corrupt_rows=1", res.stdout)

    def test_no_symlink_traversal(self):
        outside = Path(self.temp.name) / "secret.jsonl"
        outside.write_text(make_row(TRACE_A, 1, 0, "secret") + "\n", encoding="utf-8")
        (self.trace_dir / f"{TRACE_A}.jsonl").symlink_to(outside)

        res = self.run_cli(TRACE_A)
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("symlink", res.stderr.lower())

        symlink_dir = Path(self.temp.name) / "dir_link"
        symlink_dir.symlink_to(self.trace_dir)
        env = dict(os.environ, ORBIST_TRACE_DIR=str(symlink_dir))
        res_dir = self.run_cli(TRACE_A, env=env)
        self.assertNotEqual(res_dir.returncode, 0)
        self.assertIn("symlink", res_dir.stderr.lower())

    def test_sanitizes_terminal_escapes(self):
        trace_file = self.trace_dir / f"{TRACE_A}.jsonl"
        payload = "\x1b[31mRED\x1b[0m\x1b]0;pwned\x07\x00\u202eevil"
        trace_file.write_text(
            make_row(TRACE_A, 1, 0, f"evt.{payload}", {"msg": payload}) + "\n",
            encoding="utf-8",
        )

        res = self.run_cli(TRACE_A)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertNotIn("\x1b", res.stdout)
        self.assertNotIn("\x07", res.stdout)
        self.assertNotIn("\x00", res.stdout)
        self.assertNotIn("\u202e", res.stdout)
        self.assertIn("RED", res.stdout)
        self.assertIn("\\x00", res.stdout)
        self.assertIn("\\u202e", res.stdout)

        res_json = self.run_cli("--jsonl", TRACE_A)
        self.assertEqual(res_json.returncode, 0, res_json.stderr)
        self.assertNotIn("\x1b", res_json.stdout)

    def test_default_trace_dir_uses_home_and_userprofile(self):
        fake_home = Path(self.temp.name) / "fake_home"
        default_dir = fake_home / ".orbist" / "traces"
        default_dir.mkdir(parents=True)
        (default_dir / f"{TRACE_A}.jsonl").write_text(
            make_row(TRACE_A, 1, 0, "from.userprofile") + "\n", encoding="utf-8"
        )

        env = {k: v for k, v in os.environ.items() if k not in ("ORBIST_TRACE_DIR", "HOME")}
        env["USERPROFILE"] = str(fake_home)
        res = self.run_cli(TRACE_A, env=env)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("from.userprofile", res.stdout)

    def test_streams_large_file(self):
        trace_file = self.trace_dir / f"{TRACE_A}.jsonl"
        with trace_file.open("w", encoding="utf-8") as fh:
            for i in range(1, 3001):
                fh.write(make_row(TRACE_A, i, i * 2, "tick", {"i": i}) + "\n")

        res = self.run_cli("--jsonl", TRACE_A)
        self.assertEqual(res.returncode, 0, res.stderr)
        lines = res.stdout.splitlines()
        self.assertEqual(len(lines), 3001)
        summary = json.loads(lines[-1])
        self.assertEqual(summary["valid_rows"], 3000)
        self.assertEqual(summary["duration_ms"], 5998)


if __name__ == "__main__":
    unittest.main()
