"""Isolated `orbist-mobile` Rust companion harness for real-device automation."""

from __future__ import annotations

import json
import os
from pathlib import Path
import queue
import re
import shutil
import subprocess
import tempfile
import threading
import time
from typing import Any, Callable

from . import config

_LISTEN_RE = re.compile(r"^listening\s+(\S+:\d+)\s*$")


def ensure_companion_binary(root: Path | None = None, *, rebuild: bool = False) -> Path:
    base = (root or config.repo_root()).resolve()
    override = os.environ.get("ORBIST_PHONE_HOST")
    if override and Path(override).is_file() and os.access(override, os.X_OK):
        return Path(override).resolve()
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR") or (base / "target"))
    for profile in ("debug", "release"):
        cand = target_dir / profile / "orbist-mobile"
        if cand.is_file() and os.access(cand, os.X_OK) and not rebuild:
            return cand
    config.log("Building orbist-mobile companion binary...")
    cmd = ["heavy", "cargo", "build", "-p", "orbist-mobile"] if shutil.which("heavy") else ["cargo", "build", "-p", "orbist-mobile"]
    res = config.run_cmd(cmd, cwd=base, timeout=300)
    if res["exit_code"] != 0:
        raise RuntimeError(f"Failed to build orbist-mobile: {(res['stderr'] or res['stdout'])[-1200:]}")
    built = target_dir / "debug" / "orbist-mobile"
    if not built.is_file():
        raise FileNotFoundError(f"Expected orbist-mobile binary at {built}")
    return built


class CompanionSession:
    """Manages an isolated `orbist-mobile` process with stdin commands and JSON event capture."""

    def __init__(
        self,
        binary: Path,
        *,
        bind: str = "127.0.0.1:0",
        state_dir: Path | None = None,
    ) -> None:
        self.binary = binary
        self.bind = bind
        self._temp_dir: tempfile.TemporaryDirectory[str] | None = None
        if state_dir is None:
            self._temp_dir = tempfile.TemporaryDirectory(prefix="orbist-mobile-test-")
            self.state_dir = Path(self._temp_dir.name) / "state"
            self.link_file = Path(self._temp_dir.name) / "invite.link"
        else:
            self.state_dir = state_dir
            self.link_file = state_dir.parent / "invite.link"
        self.proc: subprocess.Popen[str] | None = None
        self.listen_addr: str = ""
        self.listen_port: int = 0
        self.invite_url: str = ""
        self._events: queue.Queue[dict[str, Any]] = queue.Queue()
        self.all_events: list[dict[str, Any]] = []
        self._lock = threading.Lock()
        self._reader: threading.Thread | None = None
        self.stderr_lines: list[str] = []

    def start(self, *, timeout: float = 15.0) -> None:
        if self._temp_dir is not None:
            os.chmod(self._temp_dir.name, 0o700)
        self.state_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        os.chmod(self.state_dir, 0o700)
        if self.link_file.exists():
            self.link_file.unlink()
        self.proc = subprocess.Popen(
            [
                str(self.binary),
                "--bind",
                self.bind,
                "--state",
                str(self.state_dir),
                "--link-file",
                str(self.link_file),
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        assert self.proc.stdout is not None and self.proc.stderr is not None

        def _read_stderr() -> None:
            assert self.proc and self.proc.stderr
            for line in self.proc.stderr:
                self.stderr_lines.append(line.rstrip())

        threading.Thread(target=_read_stderr, daemon=True).start()

        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            line = self.proc.stdout.readline()
            if not line:
                if self.proc.poll() is not None:
                    raise RuntimeError(f"orbist-mobile exited early ({self.proc.returncode}): {' | '.join(self.stderr_lines)}")
                time.sleep(0.05)
                continue
            m = _LISTEN_RE.match(line.strip())
            if m:
                self.listen_addr = m.group(1)
                self.listen_port = int(self.listen_addr.rsplit(":", 1)[1])
                break
        if not self.listen_addr:
            self.stop()
            raise TimeoutError(f"Timed out waiting for orbist-mobile listening line. stderr: {self.stderr_lines}")

        # Wait briefly for --link-file
        for _ in range(40):
            if self.link_file.is_file() and self.link_file.stat().st_size > 0:
                self.invite_url = self.link_file.read_text(encoding="utf-8").strip()
                break
            time.sleep(0.05)

        self._reader = threading.Thread(target=self._pump_stdout, daemon=True)
        self._reader.start()

    def _pump_stdout(self) -> None:
        assert self.proc and self.proc.stdout
        for raw in self.proc.stdout:
            text = raw.strip()
            if not text:
                continue
            try:
                parsed = json.loads(text)
            except json.JSONDecodeError:
                parsed = {"raw": text}
            with self._lock:
                self.all_events.append(parsed)
            self._events.put(parsed)

    def send_command(self, cmd: str, *, wait_reply: bool = True, timeout: float = 5.0) -> dict[str, Any] | None:
        if not self.proc or not self.proc.stdin:
            raise RuntimeError("Companion process is not running.")
        start_idx = len(self.all_events)
        self.proc.stdin.write(cmd.rstrip() + "\n")
        self.proc.stdin.flush()
        if not wait_reply:
            return None
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            with self._lock:
                if len(self.all_events) > start_idx:
                    return self.all_events[start_idx]
            time.sleep(0.05)
        return None

    def wait_event(self, predicate: Callable[[dict[str, Any]], bool], *, timeout: float = 15.0) -> dict[str, Any]:
        deadline = time.monotonic() + timeout
        seen = 0
        while True:
            with self._lock:
                snapshot = list(self.all_events)
            for ev in snapshot[seen:]:
                if isinstance(ev, dict) and predicate(ev):
                    return ev
            seen = len(snapshot)
            if time.monotonic() >= deadline:
                raise TimeoutError(f"Timed out after {timeout:.1f}s waiting for companion event (seen {len(snapshot)} events).")
            time.sleep(0.1)

    def list_phones(self) -> list[dict[str, Any]]:
        resp = self.send_command("list")
        if isinstance(resp, list):
            return resp
        if isinstance(resp, dict) and isinstance(resp.get("phones"), list):
            return resp["phones"]
        return []

    def stop(self) -> None:
        if self.proc is not None:
            try:
                if self.proc.stdin and not self.proc.stdin.closed:
                    self.proc.stdin.write("quit\n")
                    self.proc.stdin.flush()
            except OSError:
                pass
            try:
                self.proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
            self.proc = None
        if self._temp_dir is not None:
            self._temp_dir.cleanup()
            self._temp_dir = None

    def __enter__(self) -> "CompanionSession":
        self.start()
        return self

    def __exit__(self, *_: Any) -> None:
        self.stop()
