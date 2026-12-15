"""Client for parallel run B's `scripts/hosts/*` contract.

Never writes stubs. If a required host script is missing at runtime, raises
`ToolingMissingError` so the caller marks the step `blocked: tooling`.
"""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path
from typing import Any

from .budgets import FAILURE_INFRA, classify_error, should_retry_error


class ToolingMissingError(RuntimeError):
    """Raised when a required `scripts/hosts/*` executable does not exist."""


class HostCommandError(RuntimeError):
    """Raised when a host script exits non-zero or returns invalid JSON."""

    def __init__(
        self,
        message: str,
        *,
        exit_code: int,
        stdout: str = "",
        stderr: str = "",
        failure_class: str = FAILURE_INFRA,
    ) -> None:
        super().__init__(message)
        self.exit_code = exit_code
        self.stdout = stdout
        self.stderr = stderr
        self.failure_class = failure_class


class HostsClient:
    """Typed wrapper around `.agents/skills/multidevice-test/scripts/hosts/*`."""

    def __init__(self, hosts_dir: Path, *, default_timeout: int = 120) -> None:
        self.hosts_dir = hosts_dir
        self.default_timeout = default_timeout

    def _script(self, name: str) -> Path:
        path = self.hosts_dir / name
        if not path.is_file() or not os.access(path, os.X_OK):
            raise ToolingMissingError(
                f"blocked: tooling — missing executable {path}"
            )
        return path

    def _invoke(
        self,
        script_name: str,
        args: list[str],
        *,
        timeout: int | None = None,
        retry_infra: bool = True,
    ) -> dict[str, Any]:
        script = self._script(script_name)
        effective_timeout = timeout or self.default_timeout
        attempt = 0

        while True:
            try:
                proc = subprocess.run(
                    [str(script), *args],
                    capture_output=True,
                    text=True,
                    timeout=effective_timeout,
                    check=False,
                )
            except subprocess.TimeoutExpired as exc:
                err_text = f"timeout after {effective_timeout}s: {exc}"
                if retry_infra and should_retry_error(FAILURE_INFRA, attempt):
                    attempt += 1
                    continue
                raise HostCommandError(
                    f"hosts/{script_name} timed out after {effective_timeout}s",
                    exit_code=124,
                    stderr=err_text,
                    failure_class=FAILURE_INFRA,
                ) from exc

            if proc.returncode != 0:
                # hosts/exec writes the remote streams inside JSON even on failure.
                out, err = proc.stdout, proc.stderr
                if script_name == "exec":
                    try:
                        payload = json.loads(out)
                    except json.JSONDecodeError:
                        payload = None
                    if isinstance(payload, dict):
                        out = str(payload.get("stdout", ""))
                        err += str(payload.get("stderr") or payload.get("error", ""))
                detail = (err + "\n" + out if script_name == "exec" else err).strip()
                failure_class = classify_error(proc.returncode, detail)
                if retry_infra and should_retry_error(failure_class, attempt):
                    attempt += 1
                    continue
                raise HostCommandError(
                    f"hosts/{script_name} failed (exit {proc.returncode}): {detail[:500]}",
                    exit_code=proc.returncode,
                    stdout=out,
                    stderr=err,
                    failure_class=failure_class,
                )

            raw = proc.stdout.strip()
            if not raw:
                return {"ok": True, "stderr": proc.stderr}
            try:
                data = json.loads(raw)
                if isinstance(data, dict):
                    return data
                return {"result": data}
            except json.JSONDecodeError as exc:
                raise HostCommandError(
                    f"hosts/{script_name} returned non-JSON stdout: {exc}",
                    exit_code=proc.returncode,
                    stdout=proc.stdout,
                    stderr=proc.stderr,
                    failure_class=FAILURE_INFRA,
                ) from exc

    def reset(self, tier: str, host: str | None = None) -> dict[str, Any]:
        args = [tier]
        if host:
            args.extend(["--host", host])
        return self._invoke("reset", args, timeout=180)

    def init(self, tier: str, host: str | None = None) -> dict[str, Any]:
        return self._invoke("init", [tier, "--host", host] if host else [tier], timeout=180)

    def release_arches(self, tier: str, *, desktop_only: bool) -> tuple[str, ...]:
        # The real tier includes tophost, which also runs the containers.
        args = ["containers" if tier == "containers" else "real", "--architectures"]
        if desktop_only:
            args.extend(["--host", "thinkbook"])
        hosts = self._invoke("init", args, timeout=45)["architectures"]
        return ("x86_64", "arm64") if "arm64" in hosts.values() else ("x86_64",)

    def serve_release(
        self, target_checkout: Path, *, from_dir: Path | None = None
    ) -> dict[str, Any]:
        args = [str(target_checkout)]
        if from_dir is not None:
            args.extend(["--from-dir", str(from_dir)])
        return self._invoke("serve-release", args, timeout=180)

    def install(
        self, host: str, manifest_url: str, scp_dir: Path | None = None
    ) -> dict[str, Any]:
        args = [host, manifest_url]
        if scp_dir:
            args.extend(["--scp", str(scp_dir)])
        return self._invoke("install", args, timeout=300)

    def exec(
        self, host: str, cmd: list[str], *, timeout: int | None = None
    ) -> dict[str, Any]:
        return self._invoke("exec", [host, "--", *cmd], timeout=timeout)

    def netfault(
        self,
        host: str,
        fault_args: list[str],
        *,
        ttl: int = 600,
    ) -> dict[str, Any]:
        args = [host, *fault_args]
        if fault_args and fault_args[0] != "clear":
            args.extend(["--ttl", str(ttl)])
        return self._invoke("netfault", args, timeout=60)

    def phone(self, phone_args: list[str], *, timeout: int = 120) -> dict[str, Any]:
        return self._invoke("phone", phone_args, timeout=timeout)

    def collect_logs(self, host: str, outdir: Path) -> dict[str, Any]:
        return self._invoke("collect-logs", [host, str(outdir)], timeout=120)
