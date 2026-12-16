"""Focused tests for scripts/debug-trace."""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

CLI = Path(__file__).with_name("debug-trace")
TRACE_A = "0123456789abcdef0123456789abcdef"
TRACE_B = "fedcba9876543210fedcba9876543210"


def row(tid: str, seq: int, el: int, event: str, fields: dict | None = None, ts: int | None = None) -> str:
    return json.dumps({
        "trace_id": tid,
        "seq": seq,
        "ts_ms": 1700000000000 + el if ts is None else ts,
        "elapsed_ms": el,
        "event": event,
        "fields": {} if fields is None else fields,
    })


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

    def test_timeline_classification_and_summary(self):
        (self.trace_dir / f"{TRACE_A}.jsonl").write_text(
            "\n".join([
                row(TRACE_A, 1, 0, "chat.msg", {"text": "Xin chào 世界 👋"}),
                row(TRACE_A, 2, 100, "trace.loss", {"dropped": 3}),
                row(TRACE_A, 3, 1500, "conn.refused", {"ok": False}),
                row(TRACE_A, 4, 1550, "rpc.done", {"success": False}),
                row(TRACE_A, 5, 1600, "session.interrupted", {"reason": "user"}),
            ]) + "\n",
            encoding="utf-8",
        )
        res = self.run_cli(TRACE_A)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn('text="Xin chào 世界 👋"', res.stdout)
        self.assertIn("trace.loss [WARN]", res.stdout)
        self.assertIn("conn.refused [ERROR TIME_GAP(+1.400s)]", res.stdout)
        self.assertIn("rpc.done [ERROR]", res.stdout)
        self.assertIn("session.interrupted [INTERRUPT]", res.stdout)
        self.assertNotIn("session.interrupted [ERROR", res.stdout)
        self.assertIn("summary: rows=5/5 duration=1.600s slowest=+1.400s@3(conn.refused) findings=time_gaps=1,errors=2,warnings=1,interrupts=1", res.stdout)

    def test_waiting_and_explicit_stops_are_separate_from_driver_errors(self):
        path = self.trace_dir / f"{TRACE_A}.jsonl"
        path.write_text("\n".join([
            row(TRACE_A, 1, 0, "gate.refused", {"reason": "missing_approval"}),
            row(TRACE_A, 2, 1, "driver.error", {"stopped": True, "error": "other"}),
            row(TRACE_A, 3, 2, "run.failed", {"stopped": True}),
            row(TRACE_A, 4, 3, "driver.error", {"stop_requested": True, "error": "broken pipe"}),
            row(TRACE_A, 5, 4, "gate.refused", {"reason": "expired"}),
        ]) + "\n", encoding="utf-8")
        records = [json.loads(line) for line in self.run_cli("--jsonl", TRACE_A).stdout.splitlines()]
        self.assertEqual(records[0]["tags"], ["WAITING"])
        self.assertEqual(records[1]["tags"], ["INTERRUPT"])
        self.assertEqual(records[-1]["first_error_seq"], 4)
        self.assertEqual(records[-1]["errors"], 2)
        self.assertEqual(records[-1]["interrupts"], 2)

    def test_jsonl_is_valid_json_and_tracks_gaps(self):
        (self.trace_dir / f"{TRACE_A}.jsonl").write_text(
            "\n".join([
                row(TRACE_A, 1, 0, "boot", {"text": 'a "quoted" \x1b[31mred\x1b[0m'}),
                row(TRACE_A, 3, 2000, "rpc.failed", {"code": 500}),
            ]) + "\n",
            encoding="utf-8",
        )
        res = self.run_cli("--jsonl", TRACE_A)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertNotIn("\x1b", res.stdout)
        rows = [json.loads(line) for line in res.stdout.splitlines()]
        self.assertEqual(len(rows), 3)
        self.assertEqual(rows[0]["kind"], "event")
        self.assertIn("SEQ_GAP(1->3)", rows[1]["anomalies"])
        self.assertEqual(rows[2]["kind"], "summary")
        self.assertEqual(rows[2]["seq_gaps"], 1)
        self.assertEqual(rows[2]["first_error_seq"], 3)
        self.assertFalse(rows[2]["exit_seen"])

    def test_skips_corrupt_partial_mismatched_and_invalid_values(self):
        (self.trace_dir / f"{TRACE_A}.jsonl").write_text(
            "\n".join([
                row(TRACE_A, 1, 0, "start"),
                "SECRET_CORRUPT_LINE",
                row(TRACE_B, 2, 10, "foreign.secret", {"token": "DO_NOT_LEAK"}),
                '{"trace_id":"' + TRACE_A + '","seq":2,"ts_ms":1700000000000,"elapsed_ms":10,"event":"nan","fields":{"x":NaN}}',
                row(TRACE_A, 0, 20, "bad.seq"),
                row(TRACE_A, 2, 20, "bad.ts", ts=10**20),
                row(TRACE_A, 2, 20, "ok.after"),
            ]) + '\n{"trace_id":"' + TRACE_A + '","secret":"PARTIAL_LEAK',
            encoding="utf-8",
        )
        for args in ((TRACE_A,), ("--jsonl", TRACE_A)):
            res = self.run_cli(*args)
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertNotIn("SECRET_CORRUPT_LINE", res.stdout)
            self.assertNotIn("DO_NOT_LEAK", res.stdout)
            self.assertNotIn("PARTIAL_LEAK", res.stdout)
        rows = [json.loads(line) for line in self.run_cli("--jsonl", TRACE_A).stdout.splitlines()]
        summary = rows[-1]
        self.assertEqual(summary["valid"], 2)
        self.assertEqual(summary["corrupt"], 4)
        self.assertEqual(summary["mismatched"], 1)
        self.assertEqual(summary["partial_live"], 1)

    def test_validation_list_symlinks_fifo_and_escapes(self):
        for bad in (TRACE_A.upper(), "short", "../" + TRACE_A, TRACE_A + "\n"):
            self.assertEqual(self.run_cli(bad).returncode, 2)
        self.assertEqual(self.run_cli(TRACE_A).returncode, 1)

        outside = Path(self.temp.name) / "outside.jsonl"
        outside.write_text(row(TRACE_B, 1, 0, "x") + "\n", encoding="utf-8")
        (self.trace_dir / f"{TRACE_B}.jsonl").symlink_to(outside)
        self.assertNotEqual(self.run_cli(TRACE_B).returncode, 0)

        if hasattr(os, "mkfifo"):
            fifo = self.trace_dir / f"{TRACE_A}.jsonl"
            os.mkfifo(fifo)
            self.assertNotEqual(self.run_cli(TRACE_A).returncode, 0)
            fifo.unlink()

        (self.trace_dir / f"{TRACE_A}.jsonl").write_text(
            row(TRACE_A, 1, 0, "e", {"s": "\x1b[31mX\x1b[0m\u202e\x00"}) + "\n",
            encoding="utf-8",
        )
        res = self.run_cli(TRACE_A)
        self.assertEqual(res.returncode, 0, res.stderr)
        for ch in ("\x1b", "\u202e", "\x00"):
            self.assertNotIn(ch, res.stdout)

        listed = [json.loads(line)["trace_id"] for line in self.run_cli("--list", "--jsonl").stdout.splitlines()]
        self.assertEqual(listed, [TRACE_A])

    def test_summary_matches_process_and_request_without_showing_chat(self):
        path = self.trace_dir / f"{TRACE_A}.jsonl"
        path.write_text("\n".join([
            row(TRACE_A, 1, 0, "service.request", {"request_id": 7, "operation": "stop"}),
            row(TRACE_A, 2, 1, "service.request", {"coordinator_pid": 2, "request_id": 7}),
            row(TRACE_A, 3, 2, "service.reply", {"coordinator_pid": 2, "request_id": 7}),
            row(TRACE_A, 4, 3, "chat.user", {"text": "PRIVATE_MESSAGE"}),
            row(TRACE_A, 5, 4, "trace.loss", {"reason": "size_limit"}),
            row(TRACE_A, 6, 5, "process.panic", {"site": "main.rs:1"}),
            row(TRACE_A, 7, 6, "process.exit", {"panicking": True}),
        ]) + "\n", encoding="utf-8")
        result = self.run_cli("--summary", TRACE_A)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("PRIVATE_MESSAGE", result.stdout)
        self.assertIn("unanswered=1 from #1", result.stdout)
        summary = json.loads(self.run_cli("--summary", "--jsonl", TRACE_A).stdout)
        self.assertEqual(summary["first_unanswered_seq"], 1)
        self.assertEqual(summary["unanswered"], 1)
        self.assertEqual(summary["first_error_seq"], 6)
        self.assertEqual(summary["losses"], 1)
        self.assertEqual(summary["interrupts"], 1)
        self.assertTrue(summary["exit_seen"])

    def test_oversized_lines_and_float_overflow_do_not_hide_later_events(self):
        path = self.trace_dir / f"{TRACE_A}.jsonl"
        overflow = row(TRACE_A, 1, 0, "bad", {"x": "n"}).replace('"n"', "1e999")
        path.write_text("\n".join([
            row(TRACE_A, 1, 0, "large", {"text": "PRIVATE" * 40000}), overflow,
            row(TRACE_A, 1, 1, "process.exit"),
        ]) + "\n", encoding="utf-8")
        result = self.run_cli("--jsonl", TRACE_A)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("PRIVATE", result.stdout)
        events = [json.loads(line) for line in result.stdout.splitlines()]
        self.assertEqual(events[-1]["corrupt"], 2)
        self.assertEqual(events[-1]["total"], 3)
        self.assertTrue(events[-1]["exit_seen"])

    def test_default_dir_userprofile_and_streaming(self):
        fake_home = Path(self.temp.name) / "home"
        tdir = fake_home / ".orbist" / "traces"
        tdir.mkdir(parents=True)
        with (tdir / f"{TRACE_A}.jsonl").open("w", encoding="utf-8") as fh:
            for i in range(1, 2001):
                fh.write(row(TRACE_A, i, i, "tick") + "\n")
        env = {k: v for k, v in os.environ.items() if k not in ("ORBIST_TRACE_DIR", "HOME")}
        env["USERPROFILE"] = str(fake_home)
        res = self.run_cli("--jsonl", TRACE_A, env=env)
        self.assertEqual(res.returncode, 0, res.stderr)
        lines = res.stdout.splitlines()
        self.assertEqual(len(lines), 2001)
        self.assertEqual(json.loads(lines[-1])["valid"], 2000)

    def test_clean_removes_only_regular_trace_files(self):
        trace_c = "00112233445566778899aabbccddeeff"
        trace_d = "ffeeddccbbaa99887766554433221100"
        (self.trace_dir / f"{TRACE_A}.jsonl").write_text(row(TRACE_A, 1, 0, "a") + "\n", encoding="utf-8")
        (self.trace_dir / f"{TRACE_B}.jsonl").write_text(row(TRACE_B, 1, 0, "b") + "\n", encoding="utf-8")
        other = self.trace_dir / "keep.jsonl"
        other.write_text("keep\n", encoding="utf-8")
        upper = self.trace_dir / f"{TRACE_A.upper()}.jsonl"
        upper.write_text("keep\n", encoding="utf-8")
        outside = Path(self.temp.name) / "outside.jsonl"
        outside.write_text("do not delete\n", encoding="utf-8")
        link = self.trace_dir / f"{trace_c}.jsonl"
        link.symlink_to(outside)
        subdir = self.trace_dir / f"{trace_d}.jsonl"
        subdir.mkdir()
        old = time.time() - 120
        for trace_id in (TRACE_A, TRACE_B):
            os.utime(self.trace_dir / f"{trace_id}.jsonl", (old, old))
        fresh = self.trace_dir / ("9" * 32 + ".jsonl")
        fresh.touch()

        res = self.run_cli("--clean")
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(res.stdout.strip(), "Removed 2 traces; skipped 1 active")
        self.assertTrue(fresh.exists())
        self.assertFalse((self.trace_dir / f"{TRACE_A}.jsonl").exists())
        self.assertFalse((self.trace_dir / f"{TRACE_B}.jsonl").exists())
        self.assertTrue(other.exists())
        self.assertTrue(upper.exists())
        self.assertTrue(link.is_symlink())
        self.assertTrue(outside.exists())
        self.assertTrue(subdir.is_dir())

        res_again = self.run_cli("--clean", "--jsonl")
        self.assertEqual(res_again.returncode, 0, res_again.stderr)
        self.assertEqual(json.loads(res_again.stdout), {"kind": "clean", "removed": 0, "skipped": 1})

    def test_clean_handles_missing_and_symlinked_dir_and_bad_args(self):
        missing = Path(self.temp.name) / "missing"
        res = self.run_cli("--clean", env=dict(os.environ, ORBIST_TRACE_DIR=str(missing)))
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(res.stdout.strip(), "Removed 0 traces; skipped 0 active")

        (self.trace_dir / f"{TRACE_A}.jsonl").write_text(row(TRACE_A, 1, 0, "a") + "\n", encoding="utf-8")
        dir_link = Path(self.temp.name) / "dir_link"
        dir_link.symlink_to(self.trace_dir)
        res_link = self.run_cli("--clean", env=dict(os.environ, ORBIST_TRACE_DIR=str(dir_link)))
        self.assertEqual(res_link.returncode, 2)
        self.assertTrue((self.trace_dir / f"{TRACE_A}.jsonl").exists())

        self.assertEqual(self.run_cli("--clean", TRACE_A).returncode, 2)
        self.assertEqual(self.run_cli("--clean", "--list").returncode, 2)
        self.assertEqual(self.run_cli("--clean", "--summary").returncode, 2)


if __name__ == "__main__":
    unittest.main()
