"""Record step evidence and stage only explicitly referenced, sanitized artifacts."""

import getpass
import json
import os
import shlex
import re
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import quote

from .redaction import REDACTED, redact_structure, redact_text

BRANCH = "mdt-evidence"
MAX_FILE = 5_000_000


def component(value):
    name = re.sub(r"[^A-Za-z0-9._-]", "_", str(value)).strip(".")
    if not name:
        raise ValueError("Invalid evidence path component")
    return name


def assertions(expect, rc, out, err):
    rules = []
    want = expect.get("exit_code", 0)
    if want is not None:
        rules.append({"rule": "exit_code", "expected": want, "ok": rc == want,
                      "why": "ok" if rc == want else f"expected exit_code {want}, got {rc}"})
    for stream, text in (("stdout", out), ("stderr", err)):
        for suffix in ("contains", "not_contains"):
            rule = f"{stream}_{suffix}"
            for value in expect.get(rule, []):
                ok = (value in text) == (suffix == "contains")
                rules.append({"rule": rule, "expected": value, "ok": ok,
                              "why": "ok" if ok else f"{rule} failed for {value!r}"})
    return rules


def record_step(step, host, rotation, context, argv, timestamp, timeout, result,
                duration, status, failure, reason, checks, directory):
    local = host == "thinkbook"
    env = {"HOME", "PATH"} if host != "phone" else set()
    if local:
        env.update("XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME ORBIST_HOME ORBIST_CONFIG_DIR ORBIST_DATA_DIR ORBIST_STATE_DIR".split())
    secrets = [context.get("canary")]
    argv = list(argv or result.get("cmd") or step.get("command") or [])
    for i, arg in enumerate(argv):
        if i and re.fullmatch(r"--(?:[\w-]+-)?(?:token|password|secret|api-key|authkey)", argv[i-1], re.I):
            secrets.append(arg)
            argv[i] = REDACTED
        elif re.match(r"--(?:[\w-]+-)?(?:token|password|secret|api-key|authkey)=", arg, re.I):
            key, value = arg.split("=", 1)
            secrets.append(value)
            argv[i] = key + "=" + REDACTED
        elif re.fullmatch(r"[A-Za-z_]\w*=.*", arg, re.S):
            key, value = arg.split("=", 1)
            env.add(key)
            secrets.append(value)
            argv[i] = key + "=" + REDACTED
    inputs = {
        "journey_id": context.get("journey_id"), "step_id": step["id"],
        "host": host, "os": result.get("os", context.get("host_os", "android" if host == "phone" else "unknown")),
        "user": result.get("user", getpass.getuser() if local else "shell" if host == "phone" else "orbist-test"),
        "cwd": result.get("cwd", os.getcwd() if local else "/" if re.fullmatch("[cs]\\d+", host) else "unknown"),
        "argv": argv, "env_keys": sorted(env.union(result.get("env_keys", []))),
        "coordinator": rotation.get("coordinator"), "rotation": rotation,
        "timestamp": timestamp, "timeout_seconds": timeout,
    }
    clean = redact_structure(result, secrets)
    out, err = (str(clean.get(k, "")) for k in ("stdout", "stderr"))
    output = {"exit_code": clean.get("exit_code"), "duration_seconds": duration,
              "stdout_tail": "".join(out.splitlines(True)[-60:]),
              "stderr_tail": "".join(err.splitlines(True)[-60:]), "assertions": checks}
    artifacts = []
    if directory:
        log = directory / ("ldd.log" if any("ldd " in arg for arg in argv) else "full.log")
        text = f"stdout:\n{out}\nstderr:\n{err}\n"
        if step["action"] != "exec":
            text += json.dumps({k: v for k, v in clean.items() if k not in ("stdout", "stderr")})
        log.write_text(text)
        artifacts = sorted(str(p.relative_to(Path(context["evidence_dir"]).parent))
                           for p in directory.rglob("*") if p.is_file() and not p.is_symlink())
    record = {"step_id": step["id"], "host": host, "action": step["action"],
              "status": status, "failure_class": failure, "reason": reason,
              "elapsed_seconds": duration, "stdout": output["stdout_tail"], "stderr": output["stderr_tail"],
              "input": inputs, "output": output, "artifacts": artifacts}
    if step["action"] == "exec":
        record["command"] = shlex.join(argv)
    else:
        record["result"] = {k: v for k, v in clean.items() if k not in ("stdout", "stderr")}
    return redact_structure(record, secrets)


def _png(data):
    """Retain only image chunks. Drop metadata and trailing payloads."""
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        return None
    image = bytearray(data[:8])
    pos = 8
    while pos + 12 <= len(data):
        end = pos + 12 + int.from_bytes(data[pos:pos+4], "big")
        if end > len(data):
            break
        kind = data[pos+4:pos+8]
        if kind in (b"IHDR", b"PLTE", b"tRNS", b"IDAT", b"IEND"):
            image.extend(data[pos:end])
        if kind == b"IEND":
            return bytes(image)
        pos = end
    return None


def _sanitize(path, canaries):
    if path.stat().st_size > MAX_FILE:
        return None
    raw = path.read_bytes()
    if path.suffix.lower() == ".png":
        return _png(raw)
    if path.suffix.lower() not in (".txt", ".log", ".json", ".jsonl", ".toml") or b"\0" in raw:
        return None
    try:
        clean = redact_text(raw.decode(), canaries).encode()
    except UnicodeDecodeError:
        return None
    return clean if len(clean) <= MAX_FILE else None


def artifact_path(round_id, journey, step, name):
    return "rounds/" + "/".join(map(component, (round_id, journey, step, name)))


def _stage_ref(ref, root, canaries, round_id, scope_id, step_id, name_prefix, repo, staging):
    source = root / ref
    if not source.is_relative_to(root) or source.resolve() != source or not source.is_file():
        return []
    rel = source.relative_to(root)
    if not rel.parts or rel.parts[0] not in ("evidence", "explore") or ".git" in rel.parts:
        return []
    content = _sanitize(source, canaries)
    if content is None:
        return []
    name = source.name
    if rel.parts[0] == "evidence" and len(rel.parts) > 5:
        name = "-".join(rel.parts[4:])
    elif rel.parts[0] == "explore" and len(rel.parts) > 3:
        name = "-".join(rel.parts[2:])
    if name_prefix:
        name = f"{name_prefix}-{name}"
    dst = artifact_path(*(redact_text(v, canaries) for v in (round_id, scope_id, step_id, name)))
    if staging:
        target = staging / dst
        target.parent.mkdir(parents=True, exist_ok=True)
        if target.exists() and target.read_bytes() != content:
            raise ValueError(f"Conflicting evidence files for {dst}")
        target.write_bytes(content)
    url = f"https://github.com/{repo}/blob/{BRANCH}/{quote(dst)}"
    links = [f"[{Path(dst).name}]({url})"]
    if source.suffix.lower() == ".png":
        links.append(f"![{step_id}]({url}?raw=true)")
    return links


def _iter_explorer_goals(data):
    raw = data.get("explorer") if data.get("explorer") is not None else data.get("explore")
    if isinstance(raw, dict):
        for goal_id, item in raw.items():
            if isinstance(item, dict):
                yield str(item.get("goal") or item.get("id") or goal_id), item
    elif isinstance(raw, list):
        for idx, item in enumerate(raw):
            if isinstance(item, dict):
                yield str(item.get("goal") or item.get("id") or f"goal-{idx + 1}"), item


def prepare_artifacts(data, directory, repo, staging=None):
    """Attach Markdown links only for publishable files inside the supplied round."""
    root = directory.resolve()
    canaries = data.get("canaries", [])
    round_id = data["round_id"]
    for journey in data.get("journeys", []):
        for step in journey.get("steps", []):
            step["links"] = []
            for ref in step.get("artifacts", []):
                step["links"].extend(
                    _stage_ref(ref, root, canaries, round_id, journey["id"], step["step_id"],
                               journey.get("coordinator"), repo, staging)
                )
    for goal_id, goal in _iter_explorer_goals(data):
        refs = []
        for key in ("transcript", "transcript_path"):
            if goal.get(key):
                refs.append(goal[key])
        refs.extend(goal.get("artifacts", []))
        refs.extend(goal.get("evidence_refs", []))
        for item in goal.get("friction", []):
            if isinstance(item, dict):
                refs.extend(item.get("evidence_refs", []))
        goal["links"] = []
        for ref in dict.fromkeys(refs):
            goal["links"].extend(
                _stage_ref(ref, root, canaries, round_id, "explore", goal_id, None, repo, staging)
            )
    for idx, finding in enumerate(data.get("findings", [])):
        refs = list(finding.get("evidence_refs", [])) + list(finding.get("artifacts", []))
        if not refs:
            continue
        scope_id = finding.get("journey_id") or "explore"
        step_id = finding.get("step_id") or finding.get("goal") or f"finding-{idx + 1}"
        finding["links"] = []
        for ref in dict.fromkeys(refs):
            finding["links"].extend(
                _stage_ref(ref, root, canaries, round_id, scope_id, step_id, None, repo, staging)
            )


def publish(data, directory, repo, state, *, remote=None):
    state.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=state) as tmp:
        stage = Path(tmp)
        prepare_artifacts(data, directory, repo, stage)
        if not (stage / "rounds").exists():
            return

        def git(*args):
            return subprocess.run(["git", *args], cwd=stage, check=True, text=True,
                                  stdout=subprocess.PIPE).stdout.strip()

        git("init", "-q", "-b", BRANCH)
        if not remote:
            remote = f"https://github.com/{repo}.git"
            git("config", "credential.https://github.com.helper", "!gh auth git-credential")
        git("remote", "add", "origin", remote)
        if git("ls-remote", "--heads", "origin", BRANCH):
            git("fetch", "-q", "--depth=1", "origin", BRANCH)
            # Keep prior rounds in the index without checking out any remote files.
            git("reset", "--mixed", "FETCH_HEAD")
        files = [str(file.relative_to(stage)) for file in (stage / "rounds").rglob("*") if file.is_file()]
        git("add", "-f", "--", *files)
        if git("diff", "--cached", "--name-only"):
            git("-c", "user.name=multidevice-test", "-c", "user.email=multidevice-test@users.noreply.github.com",
                "commit", "-qm", f"Evidence for {component(data['round_id'])}")
            git("push", "origin", BRANCH)
