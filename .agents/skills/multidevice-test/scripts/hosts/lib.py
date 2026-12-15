#!/usr/bin/env python3
"""Shared helpers for multidevice-test host tooling (Python 3 stdlib only)."""

from __future__ import annotations

import datetime
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import subprocess
import sys
import time
from typing import Any, Iterable, Sequence

TEST_USER = "orbist-test"
NFT_TABLE = "orbist_test"
DOCKER_LABEL_KEY = "orbist-test"
DOCKER_LABEL_VAL = "1"
DOCKER_LABEL = f"{DOCKER_LABEL_KEY}={DOCKER_LABEL_VAL}"
DOCKER_NETWORK = "orbist-test-lan"
DOCKER_IMAGE = "orbist-test-node:latest"
CONTAINER_PREFIX = "orbist-test-"
CLUSTER_CONTAINERS = ("c1", "c2", "c3")
STOCK_CONTAINERS = ("s1", "s2")
STOCK_CONTAINER_SPECS: dict[str, dict[str, str]] = {
    "s1": {
        "image": "orbist-test-stock-debian12:latest",
        "dockerfile": "Dockerfile.stock-debian12",
        "base_image": "debian:12-slim",
    },
    "s2": {
        "image": "orbist-test-stock-ubuntu2204:latest",
        "dockerfile": "Dockerfile.stock-ubuntu2204",
        "base_image": "ubuntu:22.04",
    },
}
CONTAINERS = CLUSTER_CONTAINERS + STOCK_CONTAINERS
REAL_HOSTS = ("thinkbook", "dat-home", "tophost")
ALL_HOSTS = REAL_HOSTS + CONTAINERS

DESKTOP_HOSTS = ("thinkbook",)
HEADLESS_HOSTS = ("dat-home", "tophost") + CONTAINERS
HOST_INSTALL_KIND: dict[str, str] = {
    **{h: "desktop" for h in DESKTOP_HOSTS},
    **{h: "headless" for h in HEADLESS_HOSTS},
}

SSH_TARGET_ENV_VARS = {
    "dat-home": ("MDT_DATHOME_SSH", "dat-home"),
    "tophost": ("MDT_TOPHOST_SSH", "agent@dat-1"),
}

PHONE_ADDR_DEFAULT = "100.91.255.106:5555"
PHONE_OFFLINE_MSG = (
    "Phone is offline or unreachable via adb over Tailscale. "
    "Fix: enable Tailscale on phone; run `adb tcpip 5555` over USB once"
)

SERVE_HTTPS_PORT = 8443
SERVE_PATH = "/orbist-test-release"

DEFAULT_SSH_TIMEOUT = 30
DEFAULT_CMD_TIMEOUT = 120
DEFAULT_BUILD_TIMEOUT = 600

# Redaction patterns for tokens, secrets, and private keys.
_REDACT_PATTERNS: list[tuple[re.Pattern[str], str]] = [
    (
        re.compile(
            r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----"
        ),
        "[REDACTED:PRIVATE_KEY]",
    ),
    (re.compile(r"\btskey-[A-Za-z0-9_-]{8,}\b"), "[REDACTED:TSKEY]"),
    (re.compile(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b"), "[REDACTED:GH_PAT]"),
    (re.compile(r"\bgh[pousr]_[A-Za-z0-9_]{20,}\b"), "[REDACTED:GH_TOKEN]"),
    (re.compile(r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_-]{16,}\b"), "[REDACTED:API_KEY]"),
    (re.compile(r"(?i)(Bearer\s+)[A-Za-z0-9._~+/-]{12,}=*"), r"\1[REDACTED:BEARER]"),
    (
        re.compile(
            r'(?i)(\b(?:token|secret|password|passwd|api[_-]?key|auth[_-]?key|access[_-]?token|refresh[_-]?token)["\']?\s*[:=]\s*["\']?)([^\s"\',;}{]{6,})(["\']?)'
        ),
        r"\1[REDACTED:SECRET]\3",
    ),
]


# Benign sudo hostname-resolution warning emitted on hosts without /etc/hosts entry.
_SUDO_HOST_WARN_RE = re.compile(
    r"^sudo: unable to resolve host [^:\s]+: Name or service not known(?:\r?\n|$)",
    re.MULTILINE,
)


def strip_sudo_host_warning(text: str) -> str:
    """Strip benign sudo hostname-resolution warnings from captured stderr/error text."""
    if not text:
        return text
    return _SUDO_HOST_WARN_RE.sub("", text)


def skill_dir() -> Path:
    return Path(__file__).resolve().parents[2]


def repo_root() -> Path:
    # .agents/skills/multidevice-test -> parents[2] is repo root
    return skill_dir().parents[2]


def docker_dir() -> Path:
    return skill_dir() / "docker"


def state_dir() -> Path:
    override = os.environ.get("ORBIST_MDT_STATE_DIR")
    if override:
        return Path(override)
    return skill_dir() / "state"


def thinkbook_home() -> Path:
    return state_dir() / "thinkbook-home"


def desktop_locked(run=None) -> bool | None:
    """Query the user's graphical session even when invoked over SSH."""
    run = run or run_cmd
    display = run(["loginctl", "show-user", str(os.getuid()), "-p", "Display", "--value"], timeout=5)
    session = display["stdout"].strip() or "auto"
    hint = run(["loginctl", "show-session", session, "-p", "LockedHint", "--value"], timeout=5)
    if hint["exit_code"] == 0:
        return {"yes": True, "no": False}.get(hint["stdout"].strip())
    return None


def fingerprints_dir() -> Path:
    return state_dir() / "fingerprints"


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def log(msg: str) -> None:
    print(f"[hosts] {msg}", file=sys.stderr, flush=True)


def emit_json(payload: dict[str, Any]) -> None:
    print(json.dumps(payload, indent=2, sort_keys=True), flush=True)


def fail_json(
    error: str,
    *,
    code: int = 1,
    extra: dict[str, Any] | None = None,
) -> None:
    clean_error = strip_sudo_host_warning(error)
    log(f"ERROR: {clean_error}")
    payload: dict[str, Any] = {"ok": False, "error": clean_error}
    if extra:
        for key, val in extra.items():
            if key in ("stderr", "error", "adb_stderr") and isinstance(val, str):
                payload[key] = strip_sudo_host_warning(val)
            else:
                payload[key] = val
    emit_json(payload)
    sys.exit(code)


def is_container(host: str) -> bool:
    return host in CONTAINERS


def is_stock_container(host: str) -> bool:
    return host in STOCK_CONTAINERS


def container_name(host: str) -> str:
    if host not in CONTAINERS:
        raise ValueError(f"Unknown container host: {host}")
    return f"{CONTAINER_PREFIX}{host}"


def normalize_host(host: str) -> str:
    if host in ALL_HOSTS:
        return host
    if host.startswith(CONTAINER_PREFIX):
        short = host[len(CONTAINER_PREFIX):]
        if short in CONTAINERS:
            return short
    raise ValueError(f"Unknown host '{host}'. Expected one of: {', '.join(ALL_HOSTS)}")


def host_install_kind(host: str) -> str:
    """Return 'desktop' or 'headless' artifact kind for a host."""
    return HOST_INSTALL_KIND[normalize_host(host)]


def is_headless_host(host: str) -> bool:
    """Return True when the host should be installed with `install.sh --headless`."""
    return host_install_kind(host) == "headless"


def thinkbook_env(base_env: dict[str, str] | None = None) -> dict[str, str]:
    """Return an isolated environment for local thinkbook orbist-test runs."""
    home = thinkbook_home().resolve()
    env = dict(os.environ if base_env is None else base_env)
    if len(os.fsencode(home / ".local/share/orbist/local.sock")) >= 100:
        # Keep reset's process marker and backing storage under the original state root.
        env["MDT_THINKBOOK_HOME"] = str(home)
        digest = hashlib.sha256(os.fsencode(home)).hexdigest()[:16]
        alias = Path(f"/tmp/mdt-{os.getuid()}-{digest}")
        try:
            alias.symlink_to(home, target_is_directory=True)
        except FileExistsError:
            if alias.lstat().st_uid != os.getuid() or alias.readlink() != home:
                raise
        home = alias
    local_bin = str(home / ".local" / "bin")
    env["HOME"] = str(home)
    env["XDG_CONFIG_HOME"] = str(home / ".config")
    env["XDG_DATA_HOME"] = str(home / ".local" / "share")
    env["XDG_STATE_HOME"] = str(home / ".local" / "state")
    env["XDG_CACHE_HOME"] = str(home / ".cache")
    env["ORBIST_HOME"] = str(home)
    env["ORBIST_CONFIG_DIR"] = str(home / ".config" / "orbist")
    env["ORBIST_DATA_DIR"] = str(home / ".local" / "share" / "orbist")
    env["ORBIST_STATE_DIR"] = str(home / ".local" / "state" / "orbist")
    env["PATH"] = f"{local_bin}:{env.get('PATH', '/usr/local/bin:/usr/bin:/bin')}"
    return env


def ensure_thinkbook_home() -> Path:
    home = thinkbook_home()
    for rel in (
        ".local/bin",
        ".config/orbist",
        ".local/share/orbist",
        ".local/state/orbist",
        ".cache",
    ):
        (home / rel).mkdir(parents=True, exist_ok=True)
    return home


def _ssh_config_args() -> list[str]:
    user_cfg = Path.home() / ".ssh" / "config"
    if user_cfg.exists():
        return ["-F", str(user_cfg)]
    return ["-F", "/dev/null"]


def ssh_base_args(connect_timeout: int = 10) -> list[str]:
    return [
        "ssh",
        *_ssh_config_args(),
        "-o",
        "BatchMode=yes",
        "-o",
        f"ConnectTimeout={connect_timeout}",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
        "-o",
        "StrictHostKeyChecking=accept-new",
    ]


def scp_base_args(connect_timeout: int = 10) -> list[str]:
    return [
        "scp",
        *_ssh_config_args(),
        "-o",
        "BatchMode=yes",
        "-o",
        f"ConnectTimeout={connect_timeout}",
        "-o",
        "StrictHostKeyChecking=accept-new",
    ]


def run_cmd(
    argv: Sequence[str],
    *,
    timeout: int = DEFAULT_CMD_TIMEOUT,
    env: dict[str, str] | None = None,
    input_text: str | None = None,
    cwd: Path | str | None = None,
) -> dict[str, Any]:
    start = time.monotonic()
    timed_out = False
    try:
        proc = subprocess.run(
            list(argv),
            capture_output=True,
            text=True,
            timeout=timeout,
            env=env,
            input=input_text,
            cwd=str(cwd) if cwd is not None else None,
        )
        rc = proc.returncode
        stdout = proc.stdout
        stderr = strip_sudo_host_warning(proc.stderr)
    except subprocess.TimeoutExpired as exc:
        timed_out = True
        rc = 124
        stdout = exc.stdout.decode("utf-8", errors="replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
        raw_stderr = exc.stderr.decode("utf-8", errors="replace") if isinstance(exc.stderr, bytes) else (exc.stderr or "")
        stderr = strip_sudo_host_warning(raw_stderr)
        if not stderr:
            stderr = f"Command timed out after {timeout}s"
    except FileNotFoundError as exc:
        rc = 127
        stdout = ""
        stderr = strip_sudo_host_warning(str(exc))
    duration_ms = int((time.monotonic() - start) * 1000)
    return {
        "exit_code": rc,
        "stdout": stdout,
        "stderr": stderr,
        "timed_out": timed_out,
        "duration_ms": duration_ms,
    }


def ssh_target(host: str, extra_env_paths: Iterable[Path] = ()) -> str:
    if host not in SSH_TARGET_ENV_VARS:
        raise ValueError(f"Host '{host}' does not have an SSH target")
    env_var, default = SSH_TARGET_ENV_VARS[host]
    return load_env_var(env_var, extra_env_paths=extra_env_paths) or default


def ssh_user(host: str, extra_env_paths: Iterable[Path] = ()) -> str:
    target = ssh_target(host, extra_env_paths=extra_env_paths)
    if "@" in target:
        return target.split("@", 1)[0]
    return os.environ.get("USER") or "dat"


def sudo_fix_cmd(host: str, extra_env_paths: Iterable[Path] = ()) -> str:
    target = ssh_target(host, extra_env_paths=extra_env_paths)
    user = ssh_user(host, extra_env_paths=extra_env_paths)
    return (
        f"ssh {target} \"echo '{user} ALL=(ALL) NOPASSWD: ALL' | "
        f"sudo tee /etc/sudoers.d/{user}-nopasswd && sudo chmod 440 /etc/sudoers.d/{user}-nopasswd\""
    )


def is_ssh_auth_failure(res: dict[str, Any]) -> bool:
    if res.get("exit_code") != 255:
        return False
    combined = f"{res.get('stderr', '')}\n{res.get('stdout', '')}".lower()
    return "permission denied" in combined and "publickey" in combined


def default_ssh_pubkey() -> str:
    ssh_dir = Path.home() / ".ssh"
    for name in ("id_ed25519.pub", "id_rsa.pub", "id_ecdsa.pub"):
        if (ssh_dir / name).is_file():
            return f"~/.ssh/{name}"
    return "~/.ssh/id_ed25519.pub"


def ssh_auth_fix_msg(host: str, extra_env_paths: Iterable[Path] = ()) -> str:
    target = ssh_target(host, extra_env_paths=extra_env_paths)
    user = ssh_user(host, extra_env_paths=extra_env_paths)
    pubkey = default_ssh_pubkey()
    return (
        f"SSH publickey auth failed for {target}. "
        f"Authorize {pubkey} for {user} on {host} (e.g. ssh-copy-id -i {pubkey} {target})."
    )


def ssh_run(
    host: str,
    remote_cmd: str,
    *,
    timeout: int = DEFAULT_SSH_TIMEOUT,
    input_text: str | None = None,
) -> dict[str, Any]:
    target = ssh_target(host)
    argv = [*ssh_base_args(), target, remote_cmd]
    return run_cmd(argv, timeout=timeout, input_text=input_text)


def ssh_run_root_script(
    host: str,
    script: str,
    *,
    timeout: int = DEFAULT_CMD_TIMEOUT,
) -> dict[str, Any]:
    """Run a bash script via `sudo -n bash -s` on a remote real host."""
    if host not in SSH_TARGET_ENV_VARS:
        raise ValueError(f"Host '{host}' does not support remote root scripts")
    return ssh_run(host, "sudo -n bash -s", timeout=timeout, input_text=script)


def check_sudo(host: str) -> tuple[bool, str]:
    res = ssh_run(host, "sudo -n true", timeout=15)
    if res["exit_code"] == 0:
        return True, ""
    if is_ssh_auth_failure(res):
        return False, ssh_auth_fix_msg(host)
    detail = (strip_sudo_host_warning(res["stderr"]) or res["stdout"]).strip()
    return (
        False,
        f"Passwordless sudo unavailable on {host} ({detail or 'sudo -n failed'}). "
        f"Fix with: {sudo_fix_cmd(host)}",
    )


def load_env_var(name: str, extra_env_paths: Iterable[Path] = ()) -> str | None:
    """Read an env var from process env or untracked .env without logging it."""
    val = os.environ.get(name, "").strip()
    if val:
        return val
    prefix = f"{name}="
    candidates: list[Path] = [repo_root() / ".env", *extra_env_paths]
    # Also check git common dir parent in case this is a worktree
    git_res = run_cmd(["git", "rev-parse", "--git-common-dir"], timeout=5, cwd=repo_root())
    if git_res["exit_code"] == 0:
        common = Path(git_res["stdout"].strip())
        if not common.is_absolute():
            common = (repo_root() / common).resolve()
        candidates.append(common.parent / ".env")
    seen: set[Path] = set()
    for path in candidates:
        resolved = path.resolve()
        if resolved in seen or not resolved.is_file():
            continue
        seen.add(resolved)
        try:
            for raw_line in resolved.read_text(encoding="utf-8", errors="ignore").splitlines():
                line = raw_line.strip()
                if not line or line.startswith("#"):
                    continue
                if line.startswith("export "):
                    line = line[len("export "):].strip()
                if line.startswith(prefix):
                    parsed = line.split("=", 1)[1].strip().strip('"').strip("'")
                    if parsed:
                        return parsed
        except OSError:
            continue
    return None


def load_ts_authkey(extra_env_paths: Iterable[Path] = ()) -> str | None:
    """Read TS_AUTHKEY from process env or untracked .env without logging it."""
    return load_env_var("TS_AUTHKEY", extra_env_paths=extra_env_paths)


def collect_canaries(extra_canaries: Iterable[str] = ()) -> list[str]:
    canaries: list[str] = [c for c in extra_canaries if c]
    for key, val in os.environ.items():
        if key.startswith("ORBIST_CANARY") and val:
            canaries.append(val)
    ts_key = load_ts_authkey()
    if ts_key:
        canaries.append(ts_key)
    # Longest first so partial overlaps don't leave fragments
    return sorted(set(canaries), key=len, reverse=True)


def redact_text(text: str, canaries: Iterable[str] = ()) -> tuple[str, int]:
    """Redact canaries and token/secret patterns. Returns (redacted, count)."""
    count = 0
    out = text
    for canary in sorted({c for c in canaries if c}, key=len, reverse=True):
        hits = out.count(canary)
        if hits:
            out = out.replace(canary, "[REDACTED:CANARY]")
            count += hits
    for pattern, repl in _REDACT_PATTERNS:
        out, n = pattern.subn(repl, out)
        count += n
    return out, count


def build_nft_rules(
    action: str,
    *,
    uid: int | None = None,
    peer: str | None = None,
) -> str:
    """Build an idempotent nftables script for table `inet orbist_test`.

    Safety invariants:
    - Always scoped to table `inet orbist_test`.
    - NEVER blocks TCP port 22 (SSH) in either direction.
    - NEVER blocks Tailscale daemon control/WireGuard (UDP 41641, 100.100.100.100).
    - When `uid` is provided (real hosts), drops only traffic owned by `meta skuid <uid>`.
    """
    if action == "clear":
        return f"delete table inet {NFT_TABLE}\n"

    if action not in ("block-direct", "drop-peer"):
        raise ValueError(f"Unsupported nft action: {action}")

    uid_match = f"meta skuid {int(uid)} " if uid is not None else ""

    # Mandatory safety allowlist placed FIRST in both chains.
    safety_out = [
        "tcp dport 22 accept",
        "tcp sport 22 accept",
        "udp dport 41641 accept",
        "udp sport 41641 accept",
        'meta oifname "lo" accept',
        "ip daddr 100.100.100.100 accept",
    ]
    safety_in = [
        "tcp dport 22 accept",
        "tcp sport 22 accept",
        "udp dport 41641 accept",
        "udp sport 41641 accept",
        'meta iifname "lo" accept',
        "ip saddr 100.100.100.100 accept",
    ]

    out_rules = list(safety_out)
    in_rules = list(safety_in)

    if action == "block-direct":
        # Allow tailscale0 control/relay and DNS, drop direct non-tailscale traffic for orbist-test.
        out_rules.append('meta oifname "tailscale0" accept')
        out_rules.append("udp dport 53 accept")
        out_rules.append("tcp dport 53 accept")
        out_rules.append(f'{uid_match}meta oifname != "tailscale0" drop')
        in_rules.append('meta iifname "tailscale0" accept')
    elif action == "drop-peer":
        if not peer:
            raise ValueError("drop-peer requires a peer IP address")
        ip_obj = ipaddress.ip_address(peer)
        family = "ip6" if ip_obj.version == 6 else "ip"
        addr = str(ip_obj)
        out_rules.append(f"{uid_match}{family} daddr {addr} drop")
        # Inbound packets do not have skuid before socket lookup; only drop non-22/non-41641
        # when container-scoped (uid is None) or allow outbound drop to sever bidirectional comms.
        if uid is None:
            in_rules.append(f"{family} saddr {addr} drop")

    lines = [
        f"table inet {NFT_TABLE} {{",
        "    chain output {",
        "        type filter hook output priority 0; policy accept;",
        *[f"        {rule}" for rule in out_rules],
        "    }",
        "    chain input {",
        "        type filter hook input priority 0; policy accept;",
        *[f"        {rule}" for rule in in_rules],
        "    }",
        "}",
    ]
    return "\n".join(lines) + "\n"


def write_fingerprint(name: str, data: dict[str, Any]) -> Path:
    fdir = fingerprints_dir()
    fdir.mkdir(parents=True, exist_ok=True)
    path = fdir / f"{name}.json"
    path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return path


def find_adb() -> str | None:
    found = shutil.which("adb")
    if found:
        return found
    local_bin = Path.home() / ".local" / "bin" / "adb"
    if local_bin.is_file() and os.access(local_bin, os.X_OK):
        return str(local_bin)
    for candidate in (
        os.environ.get("ANDROID_HOME", ""),
        os.environ.get("ANDROID_SDK_ROOT", ""),
        str(Path.home() / ".local" / "share" / "android-sdk"),
        str(Path.home() / "Android" / "Sdk"),
        "/usr/lib/android-sdk",
    ):
        if not candidate:
            continue
        p = Path(candidate) / "platform-tools" / "adb"
        if p.is_file() and os.access(p, os.X_OK):
            return str(p)
    return None


def stop_release_server() -> None:
    pid_file = state_dir() / "serve-http.pid"
    try:
        pid = int(pid_file.read_text())
        # A stale pid file must never kill an unrelated process.
        if 1 < pid <= 2**31 - 1:
            args = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
            directory = os.fsencode((state_dir() / "release-serve").resolve())
            if args[1:3] == [b"-m", b"http.server"] and directory in args:
                os.kill(pid, signal.SIGTERM)
    except (ValueError, FileNotFoundError, ProcessLookupError):
        pass
    pid_file.unlink(missing_ok=True)


def remove_release_mount() -> bool:
    status = run_cmd(["tailscale", "serve", "status", "--json"], timeout=10)
    if status["exit_code"]:
        return False
    try:
        web = json.loads(status["stdout"]).get("Web") or {}
    except json.JSONDecodeError:
        return False
    for host, config in web.items():
        if not host.endswith(f":{SERVE_HTTPS_PORT}"):
            continue
        handlers = config.get("Handlers") or {}
        if SERVE_PATH in handlers or SERVE_PATH + "/" in handlers:
            result = run_cmd(
                ["tailscale", "serve", f"--https={SERVE_HTTPS_PORT}", f"--set-path={SERVE_PATH}", "off"],
                timeout=15,
            )
            return result["exit_code"] == 0
    return False


def local_tailscale_info() -> dict[str, Any]:
    res = run_cmd(["tailscale", "status", "--json"], timeout=10)
    if res["exit_code"] != 0:
        return {"dns_name": None, "hostname": None, "ips": []}
    try:
        data = json.loads(res["stdout"])
    except json.JSONDecodeError:
        return {"dns_name": None, "hostname": None, "ips": []}
    self_node = data.get("Self") or {}
    dns = (self_node.get("DNSName") or "").rstrip(".") or None
    return {
        "dns_name": dns,
        "hostname": self_node.get("HostName"),
        "ips": self_node.get("TailscaleIPs") or [],
    }


def shell_join(argv: Sequence[str]) -> str:
    return " ".join(shlex.quote(a) for a in argv)
