"""Explorer workspace preparation, user-doc extraction, and anti-leakage checks."""

from __future__ import annotations

import datetime
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
from typing import Any

from .redaction import redact_text

SKILL_DIR = Path(__file__).resolve().parents[2]
HOSTS_EXEC = SKILL_DIR / "scripts" / "hosts" / "exec"
HOSTS_SCREENSHOT = SKILL_DIR / "scripts" / "hosts" / "screenshot"

PREDEFINED_GOALS: dict[str, dict[str, Any]] = {
    "connect-three": {
        "title": "Install Orbist on all three machines and connect them",
        "description": (
            "As a first-time user with three machines, install Orbist using only the public "
            "documentation and CLI help, start the service on each machine, and connect them "
            "into one working fleet."
        ),
        "default_hosts": ["c1", "c2", "c3"],
        "related_cases": ["N08", "N11", "I07", "N02"],
    },
    "run-remote-task": {
        "title": "Run a task on tophost from the desktop",
        "description": (
            "Using the desktop app and CLI help, connect to the fleet and run a task on "
            "tophost from thinkbook, verifying you can see its status and output."
        ),
        "default_hosts": ["thinkbook", "tophost"],
        "related_cases": ["N06", "N01"],
    },
    "offline-visibility": {
        "title": "See which machine is offline",
        "description": (
            "Inspect the fleet when one machine goes offline, determine whether the UI/CLI "
            "clearly shows which machine is offline and why, and verify recovery when it returns."
        ),
        "default_hosts": ["thinkbook", "dat-home", "tophost"],
        "related_cases": ["N05", "N03"],
    },
    "revoke-rejoin": {
        "title": "Revoke dat-home and rejoin it",
        "description": (
            "Revoke dat-home from the fleet so it can no longer access the coordinator, "
            "confirm revocation took effect, then rejoin dat-home cleanly."
        ),
        "default_hosts": ["thinkbook", "dat-home"],
        "related_cases": ["N10"],
    },
}

# Patterns that must never appear in an explorer brief (source-tree leakage).
SOURCE_LEAK_PATTERNS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("crates_path", re.compile(r"\bcrates/[A-Za-z0-9_./-]+")),
    ("rust_file", re.compile(r"\b[A-Za-z0-9_/-]+\.rs\b")),
    ("cargo_toml", re.compile(r"\bCargo\.toml\b")),
    ("target_release", re.compile(r"\btarget/(?:release|debug)/")),
    ("adr_doc", re.compile(r"\bdocs/adr/[A-Za-z0-9_.-]+")),
    ("src_path", re.compile(r"(?<![A-Za-z0-9_-])src/[A-Za-z0-9_./-]+")),
)

_MD_LINK_INTERNAL_RE = re.compile(
    r"\[([^\]]+)\]\(([^)]*(?:crates/|docs/adr/|docs/|src/|parity|Cargo\.toml|\.rs)[^)]*)\)"
)
_FRONTMATTER_RE = re.compile(r"\A---\s*\n.*?\n---\s*\n", re.DOTALL)


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def sanitize_goal_slug(goal: str) -> str:
    slug = re.sub(r"[^a-zA-Z0-9_-]+", "-", goal.strip().lower()).strip("-")
    if not slug:
        raise ValueError("Goal must contain at least one alphanumeric character")
    return slug


def strip_frontmatter(text: str) -> str:
    return _FRONTMATTER_RE.sub("", text, count=1).strip()


def sanitize_user_doc(text: str, *, target_checkout: Path | None = None) -> str:
    """Remove internal repo/source paths from user-facing markdown while keeping user guidance."""
    cleaned = strip_frontmatter(text)
    if target_checkout is not None:
        cleaned = cleaned.replace(str(target_checkout.resolve()), "<target>")
        cleaned = cleaned.replace(str(target_checkout), "<target>")

    # Replace markdown links to internal repo paths with their visible link text.
    cleaned = _MD_LINK_INTERNAL_RE.sub(r"\1", cleaned)

    # Filter out any remaining lines that still reference internal source paths.
    out_lines: list[str] = []
    for line in cleaned.splitlines():
        if any(pat.search(line) for _, pat in SOURCE_LEAK_PATTERNS):
            continue
        out_lines.append(line)
    return redact_text("\n".join(out_lines)).strip()


def find_source_leaks(text: str, *, target_checkout: Path | None = None) -> list[str]:
    """Return a list of any source-path leakage violations found in `text`."""
    leaks: list[str] = []
    for name, pat in SOURCE_LEAK_PATTERNS:
        for match in pat.finditer(text):
            leaks.append(f"{name}: {match.group(0)}")
    if target_checkout is not None:
        for variant in {str(target_checkout), str(target_checkout.resolve())}:
            if variant and variant in text:
                leaks.append(f"checkout_path: {variant}")
    return leaks


def discover_target_checkout(
    *,
    explicit: Path | None = None,
    round_dir: Path | None = None,
    state_dir: Path | None = None,
) -> Path | None:
    """Locate the read-only target product checkout for user docs and --help."""
    if explicit is not None:
        return explicit.resolve()

    if round_dir is not None:
        rjson = round_dir / "round.json"
        if rjson.is_file():
            try:
                data = json.loads(rjson.read_text(encoding="utf-8"))
                src = data.get("source_dir")
                if src and Path(src).is_dir():
                    return Path(src).resolve()
            except (OSError, json.JSONDecodeError):
                pass

    search_roots: list[Path] = []
    if state_dir is not None:
        search_roots.append(state_dir / "worktrees")
    search_roots.append(SKILL_DIR / "state" / "worktrees")

    # Also check git common dir parent's skill state worktrees (when running in a git worktree).
    try:
        proc = subprocess.run(
            ["git", "rev-parse", "--git-common-dir"],
            capture_output=True,
            text=True,
            timeout=5,
            cwd=str(SKILL_DIR),
            check=False,
        )
        if proc.returncode == 0 and proc.stdout.strip():
            common = Path(proc.stdout.strip())
            if not common.is_absolute():
                common = (SKILL_DIR / common).resolve()
            search_roots.append(
                common.parent / ".agents" / "skills" / "multidevice-test" / "state" / "worktrees"
            )
    except OSError:
        pass

    for root in search_roots:
        if not root.is_dir():
            continue
        candidates = sorted(
            [p for p in root.iterdir() if p.is_dir()],
            key=lambda p: p.name,
            reverse=True,
        )
        if candidates:
            return candidates[0].resolve()
    repo_root = SKILL_DIR.parents[2]
    if (repo_root / "README.md").is_file():
        return repo_root.resolve()
    return None


def collect_user_docs(target_checkout: Path | None) -> list[tuple[str, str]]:
    """Collect sanitized user-facing docs (README + site/src/content/docs/**/*.md) only."""
    if target_checkout is None or not target_checkout.is_dir():
        return []

    docs: list[tuple[str, str]] = []
    readme = target_checkout / "README.md"
    if readme.is_file():
        text = sanitize_user_doc(
            readme.read_text(encoding="utf-8", errors="replace"),
            target_checkout=target_checkout,
        )
        if text:
            docs.append(("README", text))

    site_docs_root = target_checkout / "site" / "src" / "content" / "docs"
    if site_docs_root.is_dir():
        for md_path in sorted(site_docs_root.rglob("*.md")):
            rel = md_path.relative_to(site_docs_root).as_posix()
            text = sanitize_user_doc(
                md_path.read_text(encoding="utf-8", errors="replace"),
                target_checkout=target_checkout,
            )
            if text:
                docs.append((f"Site doc: {rel}", text))

    return docs


def collect_cli_help(target_checkout: Path | None) -> dict[str, str]:
    """Capture `--help` output from built user binaries without exposing build paths."""
    if target_checkout is None or not target_checkout.is_dir():
        return {}

    rel_dir = target_checkout / "target" / "release"
    help_outputs: dict[str, str] = {}
    for bin_name in ("orbist", "orbist-headless"):
        bin_path = rel_dir / bin_name
        if not bin_path.is_file() or not os.access(bin_path, os.X_OK):
            continue
        try:
            proc = subprocess.run(
                [str(bin_path), "--help"],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            raw = (proc.stdout or proc.stderr or "").strip()
            if raw:
                sanitized = sanitize_user_doc(raw, target_checkout=target_checkout)
                help_outputs[bin_name] = sanitized
        except (OSError, subprocess.TimeoutExpired):
            continue
    return help_outputs


def build_shim_script(
    *,
    hosts_exec: Path,
    transcript_path: Path,
    goal_slug: str,
) -> str:
    """Build the executable command-recording shim (`bin/run-on`)."""
    return (
        "#!/usr/bin/env bash\n"
        "set -euo pipefail\n"
        f"export MDT_EXPLORE_TRANSCRIPT={shlex.quote(str(transcript_path))}\n"
        f"export MDT_EXPLORE_GOAL={shlex.quote(goal_slug)}\n"
        f"exec {shlex.quote(str(hosts_exec))} --transcript {shlex.quote(str(transcript_path))} "
        f"--goal {shlex.quote(goal_slug)} \"$@\"\n"
    )


def build_screenshot_shim_script(
    *,
    hosts_screenshot: Path,
    screenshots_dir: Path,
    transcript_path: Path,
    goal_slug: str,
) -> str:
    """Build the executable screenshot wrapper (`bin/screenshot`)."""
    return (
        "#!/usr/bin/env bash\n"
        "set -euo pipefail\n"
        'if [ "$#" -lt 2 ]; then\n'
        '  echo "Usage: screenshot <thinkbook|phone> <name.png> [extra args...]" >&2\n'
        "  exit 2\n"
        "fi\n"
        'HOST="$1"\n'
        'NAME="$2"\n'
        "shift 2\n"
        'case "$NAME" in\n'
        '  /*) OUT="$NAME" ;;\n'
        f'  *) OUT={shlex.quote(str(screenshots_dir))}/"$NAME" ;;\n'
        "esac\n"
        f"exec {shlex.quote(str(hosts_screenshot))} \"$HOST\" \"$OUT\" "
        f"--transcript {shlex.quote(str(transcript_path))} --goal {shlex.quote(goal_slug)} \"$@\"\n"
    )


def render_brief_markdown(
    *,
    goal_slug: str,
    goal_title: str,
    goal_description: str,
    hosts: list[str],
    budget_steps: int,
    budget_minutes: int,
    shim_path: Path,
    screenshot_shim_path: Path,
    transcript_path: Path,
    findings_path: Path,
    user_docs: list[tuple[str, str]],
    cli_help: dict[str, str],
) -> str:
    """Render the self-contained user-only explorer brief markdown."""
    hosts_str = ", ".join(hosts)
    lines: list[str] = [
        f"# New-User Explorer Brief: {goal_title}",
        "",
        f"- **Goal ID**: `{goal_slug}`",
        f"- **Target hosts**: `{hosts_str}`",
        f"- **Budget**: at most `{budget_steps}` commands or `{budget_minutes}` minutes",
        f"- **Command shim**: `./bin/run-on <host> -- <cmd...>`",
        f"- **Screenshot helper**: `./bin/screenshot <thinkbook|phone> <step-name>.png`",
        f"- **Transcript (auto-recorded)**: `./transcript.jsonl`",
        f"- **Output findings file**: `./findings.json`",
        "",
        "## Your Goal",
        "",
        goal_description,
        "",
        "## Rules (First-Time User Persona)",
        "",
        "1. Act strictly like a new user seeing Orbist for the first time.",
        "2. Use ONLY the public docs below, `--help` output on the hosts, and the desktop/phone UI.",
        "3. Do NOT inspect any repository source code, internal design notes, or test harness scripts.",
        "4. Run EVERY host command through the command shim so the transcript records exact inputs and outputs.",
        "5. Capture a screenshot with the screenshot helper on every visible desktop or phone state change.",
        "6. Record every stumble, confusing message, dead end, or doc mismatch as a friction item.",
        "7. Stop as soon as the goal succeeds, you hit a hard blocker, or you reach the budget.",
        "",
        "## Required Output (`findings.json`)",
        "",
        "Write a single JSON object to the output findings file with this schema:",
        "",
        "```json",
        json.dumps(
            {
                "goal": goal_slug,
                "status": "pass | fail | blocked",
                "steps_taken": 0,
                "time_to_goal_s": 0,
                "transcript": "./transcript.jsonl",
                "screenshots": [],
                "friction": [
                    {
                        "kind": "ux | bug | docs",
                        "severity": "high | medium | low",
                        "title": "Short summary of the stumble or defect",
                        "what_happened": "Exact observed behavior and error text",
                        "expected": "Expected user experience (cite spec case ID if known, e.g. N08)",
                        "evidence": ["./transcript.jsonl#L1"],
                    }
                ],
            },
            indent=2,
        ),
        "```",
        "",
        "## CLI `--help` Reference",
        "",
    ]

    if cli_help:
        for name, output in cli_help.items():
            lines.extend([f"### `{name} --help`", "", "```text", output, "```", ""])
    else:
        lines.extend(
            [
                "_No prebuilt CLI help captured; run `<shim> <host> -- orbist --help` or `orbist-headless --help` after install._",
                "",
            ]
        )

    lines.extend(["## Public User Documentation", ""])
    if user_docs:
        for heading, content in user_docs:
            lines.extend([f"### {heading}", "", content, ""])
    else:
        lines.extend(["_No public documentation files were found in the target checkout._", ""])

    return "\n".join(lines).strip() + "\n"


def prepare_explorer_workspace(
    *,
    goal: str,
    round_dir: Path,
    hosts: list[str] | None = None,
    goal_text: str | None = None,
    target_checkout: Path | None = None,
    budget_steps: int = 25,
    budget_minutes: int = 15,
    dry_run: bool = False,
    hosts_exec: Path = HOSTS_EXEC,
    hosts_screenshot: Path = HOSTS_SCREENSHOT,
) -> dict[str, Any]:
    """Create `<round_dir>/explore/<goal>/` with brief, shims, and leak check."""
    goal_slug = sanitize_goal_slug(goal)
    preset = PREDEFINED_GOALS.get(goal_slug)
    goal_title = preset["title"] if preset else goal
    goal_description = goal_text or (preset["description"] if preset else f"Accomplish the goal as a first-time user: {goal}")
    resolved_hosts = list(hosts) if hosts else list(preset["default_hosts"] if preset else ["c1", "c2", "c3"])

    checkout = discover_target_checkout(explicit=target_checkout, round_dir=round_dir)
    user_docs = collect_user_docs(checkout)
    cli_help = collect_cli_help(checkout)

    ws_dir = round_dir.resolve() / "explore" / goal_slug
    bin_dir = ws_dir / "bin"
    screenshots_dir = ws_dir / "screenshots"
    brief_path = ws_dir / "brief.md"
    transcript_path = ws_dir / "transcript.jsonl"
    findings_path = ws_dir / "findings.json"
    shim_path = bin_dir / "run-on"
    screenshot_shim_path = bin_dir / "screenshot"
    meta_path = ws_dir / "workspace.json"

    brief_text = render_brief_markdown(
        goal_slug=goal_slug,
        goal_title=goal_title,
        goal_description=goal_description,
        hosts=resolved_hosts,
        budget_steps=budget_steps,
        budget_minutes=budget_minutes,
        shim_path=shim_path,
        screenshot_shim_path=screenshot_shim_path,
        transcript_path=transcript_path,
        findings_path=findings_path,
        user_docs=user_docs,
        cli_help=cli_help,
    )

    leaks = find_source_leaks(brief_text, target_checkout=checkout)
    if leaks:
        raise ValueError(f"Explorer brief failed anti-leakage check: {'; '.join(leaks[:5])}")

    bin_dir.mkdir(parents=True, exist_ok=True)
    screenshots_dir.mkdir(parents=True, exist_ok=True)
    brief_path.write_text(brief_text, encoding="utf-8")

    shim_path.write_text(
        build_shim_script(
            hosts_exec=hosts_exec,
            transcript_path=transcript_path,
            goal_slug=goal_slug,
        ),
        encoding="utf-8",
    )
    shim_path.chmod(0o755)

    screenshot_shim_path.write_text(
        build_screenshot_shim_script(
            hosts_screenshot=hosts_screenshot,
            screenshots_dir=screenshots_dir,
            transcript_path=transcript_path,
            goal_slug=goal_slug,
        ),
        encoding="utf-8",
    )
    screenshot_shim_path.chmod(0o755)

    if not transcript_path.exists():
        transcript_path.write_text("", encoding="utf-8")

    meta: dict[str, Any] = {
        "ok": True,
        "goal": goal_slug,
        "goal_title": goal_title,
        "hosts": resolved_hosts,
        "dry_run": dry_run,
        "budget_steps": budget_steps,
        "budget_minutes": budget_minutes,
        "created_at": utc_now(),
        "workspace_dir": str(ws_dir),
        "brief_path": str(brief_path),
        "shim_path": str(shim_path),
        "screenshot_shim_path": str(screenshot_shim_path),
        "transcript_path": str(transcript_path),
        "findings_path": str(findings_path),
        "screenshots_dir": str(screenshots_dir),
        "docs_included": [title for title, _ in user_docs],
        "cli_help_included": sorted(cli_help.keys()),
        "leak_check_passed": True,
    }
    meta_path.write_text(json.dumps(meta, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return meta
