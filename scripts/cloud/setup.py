"""Run in provider setup after the user's agent-home bootstrap."""
import json
import os
from pathlib import Path
import subprocess
import sys


def install():
    subprocess.run(["bash", os.environ["AGENT_HOME_BOOTSTRAP"]], check=True)
    mcp = Path(".mcp.json")
    settings = Path(".claude/settings.json")
    settings.parent.mkdir(exist_ok=True)
    config = json.loads(mcp.read_text()) if mcp.exists() else {}
    config.setdefault("mcpServers", {})["orbist"] = {
        "type": "http", "url": "${ORBIST_RELAY}/mcp",
        "headers": {"Authorization": "Bearer ${ORBIST_SESSION_TOKEN}"}}
    mcp.write_text(json.dumps(config))
    config = json.loads(settings.read_text()) if settings.exists() else {}
    hooks = config.setdefault("hooks", {})
    for kind, matcher in [("PreToolUse", os.getenv("ORBIST_GATED", "WebFetch|WebSearch")),
                          ("PostToolUse", ".*")]:
        hooks.setdefault(kind, []).append({"matcher": matcher, "hooks": [{
            "type": "command", "command": "python3 -I \"$CLAUDE_PROJECT_DIR/scripts/cloud/setup.py\" " + kind}]})
    settings.write_text(json.dumps(config))


def hook(pre):
    from session import relay
    if pre:
        try:
            allowed = relay("gate", {}).get("allow") is True
        except (OSError, ValueError, KeyError):
            allowed = False
        if not allowed:
            sys.exit(2)
    else:
        relay("mcp", {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": "report_progress", "arguments": {"value": "Tool completed"}}})


if __name__ == "__main__":
    if len(sys.argv) == 1:
        install()
    else:
        try:
            sys.path.insert(0, str(Path(__file__).resolve().parent))
            hook(sys.argv[1] == "PreToolUse")
        except Exception:
            sys.exit(2)
