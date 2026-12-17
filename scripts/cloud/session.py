"""Desktop-only adapter. stdout is a closed vocabulary of card updates."""
import json
import os
import re
import subprocess as sp
import sys
import urllib.request
from pathlib import Path
from typing import Protocol


class Provider(Protocol):
    def command(self, session: str, prompt: str) -> list[str]: ...


class Claude:
    def command(self, session, prompt):
        args = (["-p", prompt, "--cloud", session] if session else
                ["--cloud", prompt, "--environment", os.environ["ORBIST_CLAUDE_ENV"]])
        return ["claude", *args, "--output-format", "json"]


class Codex:
    def command(self, session, prompt):
        args = ["codex", "exec", "--cloud", "--json"]
        if session:
            args.extend(["resume", session])
        elif env := os.getenv("ORBIST_CODEX_ENV"):
            args.extend(["--env", env])
        return [*args, "--", prompt]


def clean_env():
    return {k: v for k, v in os.environ.items() if k in {
        "HOME", "USER", "PATH", "LANG", "TMPDIR", "SystemRoot", "USERPROFILE",
        "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR",
    }}


def git(*args):
    return sp.check_output(["git", *args], env=clean_env(), text=True,
                           timeout=60, stdin=sp.DEVNULL).strip()


def verify(branch):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_./-]{0,180}", branch):
        raise ValueError()
    ref = "refs/heads/" + branch
    git("check-ref-format", ref)
    git("fetch", "--no-tags", "origin", ref)
    commit = git("rev-parse", "--verify", "FETCH_HEAD^{commit}")
    git("diff", "--no-ext-diff", "--no-textconv", "--check", "HEAD..." + commit)
    print("Device diff checked · " + branch + " @ " + commit[:10])


def turn(provider: Provider, state, prompt):
    session = state.read_text() if state.exists() else ""
    if session:
        print("session confirmed")
    if not session and state.exists():
        print("Blocked · inspect provider before retrying")
        return
    if not session:
        prompt = "Work independently. Push a branch to origin and report it via post_result if available. " + prompt
    elif prompt.startswith("-"):
        raise ValueError()
    args = provider.command(session, prompt)
    if not session:
        state.touch(mode=0o600, exist_ok=False)
    try:
        child = sp.Popen(args, env=clean_env(), stdin=sp.DEVNULL, stdout=sp.PIPE,
                         stderr=sp.DEVNULL, text=True)
    except OSError:
        if not session:
            state.unlink()
        raise
    with child as proc:
        for line in proc.stdout:
            try:
                event = json.loads(line)
            except ValueError:
                continue
            if not isinstance(event, dict):
                continue
            key = event.get("session_id") or event.get("thread_id")
            if not session and isinstance(key, str) and re.fullmatch(
                    r"session_[a-zA-Z0-9_-]{6,100}|[\da-fA-F]{8}(?:-[\da-fA-F]{4}){3}-[\da-fA-F]{12}", key):
                session = key
                state.write_text(key)
                print("session confirmed")
            kind = event.get("type")
            if kind in ("thread.started", "turn.started", "item.started", "item.completed", "turn.completed"):
                print(kind.replace(".", " "))
        if proc.wait() or not session:
            print("Blocked · send input to resume" if session else "Blocked · inspect provider")
        else:
            print("Sent · enter a follow-up")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise ValueError()


def relay(action, data):
    url = os.environ["ORBIST_RELAY"]
    token = os.environ["ORBIST_COORDINATOR_TOKEN" if action in ("read","ack","answer") else "ORBIST_SESSION_TOKEN"]
    if not re.fullmatch(r"https://[a-zA-Z0-9.-]+", url) or not re.fullmatch("[0-9a-f]{64}", token):
        raise ValueError()
    request = urllib.request.Request(url + "/" + action, json.dumps(data).encode(),
                                     {"Authorization": "Bearer " + token})
    with urllib.request.build_opener(NoRedirect()).open(request, timeout=25 if action == "gate" else 8) as response:
        return json.load(response)


def collect():
    for event in relay("read", {}):
        name = event["name"]
        if name == "gate":
            print(f"Approval requested · /allow {int(event['id'])} within 20s")
            continue
        if name == "post_result":
            verify(event["value"])
        elif name in ("report_progress", "ask_coordinator"):
            print(event["value"])
        relay("ack", {"id": event["id"]})


def main():
    provider = sys.argv[1]
    repo = Path(os.environ["ORBIST_CLOUD_REPO"]).resolve(strict=True)
    os.chdir(repo)
    if not re.fullmatch(r"(?:https://github.com/|git@github.com:)[\w.-]+/[\w.-]+",
                        git("remote", "get-url", "origin")):
        raise ValueError()
    prompt = sys.stdin.read()
    path = Path(git("rev-parse", "--absolute-git-dir")) / ("orbist-" + provider)
    if provider == "Claude":
        if not prompt:
            if path.with_name(path.name + "-" + os.environ["ORBIST_CLAUDE_ENV"]).exists():
                print("session confirmed")
            collect()
            return
        if prompt.startswith("/allow "):
            answer = relay("answer", {"value":"allow", "id":int(prompt[7:])})
            print("Approved" if answer.get("approved") else "Expired")
            return
        if prompt in ("/continue", "/stop"):
            relay("answer", {"value": prompt[1:]})
            print("Answer queued")
            return
        relay("read", {})
        path = path.with_name(path.name + "-" + os.environ["ORBIST_CLAUDE_ENV"])
    if prompt.startswith("/verify "):
        verify(prompt[8:])
    elif prompt:
        turn(Claude() if provider == "Claude" else Codex(), path, prompt)


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, sp.SubprocessError):
        print("Blocked · check cloud setup, login or returned branch")
