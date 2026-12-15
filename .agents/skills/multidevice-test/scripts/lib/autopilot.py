"""Autopilot state machine for multi-device test rounds.

Reads round.json, triage/, explore/, and filed GitHub issues/PRs and emits
idempotent, ready-to-execute actions for the orchestrating agent.
"""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
from typing import Any, Callable

from .budgets import FAILURE_BLOCKED_HUMAN
from .explore_merge import normalize_title
from .explore_workspace import (
    PREDEFINED_GOALS,
    detect_round_tier,
    resolve_goal_for_tier,
)
from .reporting import (
    FIXES_ISSUE_RE,
    fix_issue_numbers,
    is_finding_issue,
    list_open_issues,
    build_round_title,
    compute_fingerprint,
    extract_fingerprint,
    _journey_failing_fingerprints,
)

SKILL_DIR = Path(__file__).resolve().parents[2]
SCRIPTS_DIR = SKILL_DIR / "scripts"

DEFAULT_EXPLORE_GOALS: tuple[str, ...] = (
    "connect-three",
    "run-remote-task",
    "offline-visibility",
    "revoke-rejoin",
)
DEFAULT_MAX_FIXES: int = 2

_FENCE_TEXT_RE = re.compile(r"```text\s*\n(.*?)\n```", re.DOTALL)
_SLUG_BAD_RE = re.compile(r"[^A-Za-z0-9._-]+")
_CASE_PREFIX_RE = re.compile(r"^\[[^\]]+\]\s*")

FIX_PROMPT_TEMPLATE = (
    "Fix GitHub issue #<ISSUE_NUM> on a stacked branch based on `<TESTED_BRANCH>`.\n"
    "Read the issue body for repro, evidence, root cause, proposed fix, and verify steps.\n"
    "Keep the change minimal, add/update targeted unit tests, run only targeted tests\n"
    "for changed files; the controller runs the full gate after merging, and open a PR\n"
    "targeting `<TESTED_BRANCH>` with `Fixes #<ISSUE_NUM>`."
)

JOURNEY_REPAIR_PROMPT_TEMPLATE = (
    "Repair the multi-device test harness journey `<JOURNEY_FILE>` (journey `<JOURNEY_ID>`) "
    "on a stacked branch based on `<TESTED_BRANCH>`.\n"
    "Finding: <TITLE>\n"
    "Root cause: <ROOT_CAUSE>\n"
    "Issues to fix:\n"
    "<ISSUES>\n"
    "Proposed corrected steps:\n"
    "<CORRECTED_STEPS>\n"
    "Keep the change scoped to `.agents/skills/multidevice-test/`, validate with "
    "`python3 -m unittest .agents/skills/multidevice-test/tests/test_journeys.py`, "
    "and open a PR targeting `<TESTED_BRANCH>` mentioning `<JOURNEY_FILE>` and `journey-repair`."
)

NON_FAILED_JOURNEY_STATUSES: frozenset[str] = frozenset(
    {"pass", "passed", "skipped", "not-implemented", "needs_human"}
)

GhIssuesFn = Callable[[str], list[dict[str, Any]]]
GhPrsFn = Callable[[str], list[dict[str, Any]]]


def detect_repo(cwd: Path | None = None) -> str:
    """Detect owner/repo from git origin remote, defaulting to datamonsterr/orbist."""
    try:
        proc = subprocess.run(
            ["git", "remote", "get-url", "origin"],
            cwd=str(cwd) if cwd else None,
            capture_output=True,
            text=True,
            check=False,
        )
        url = proc.stdout.strip()
        if "github.com" in url:
            tail = url.split("github.com")[-1].lstrip(":/")
            if tail.endswith(".git"):
                tail = tail[:-4]
            if "/" in tail:
                return tail
    except OSError:
        pass
    return "datamonsterr/orbist"


def _load_fenced_template(path: Path) -> str:
    text = path.read_text(encoding="utf-8")
    match = _FENCE_TEXT_RE.search(text)
    if match:
        return match.group(1).strip()
    return text.strip()


def _slugify(value: str) -> str:
    cleaned = _SLUG_BAD_RE.sub("-", value.strip()).strip("-")
    return cleaned or "item"


def _extract_failed_fingerprints(round_data: dict[str, Any]) -> list[dict[str, str]]:
    """Return unique failed fingerprints in deterministic first-seen order."""
    seen_fps: set[str] = set()
    used_slugs: set[str] = set()
    items: list[dict[str, str]] = []

    for journey in round_data.get("journeys", []):
        status = str(journey.get("status", "")).strip().lower()
        if journey.get("failure_class") == "environment" or status in NON_FAILED_JOURNEY_STATUSES:
            continue
        fps = _journey_failing_fingerprints(journey)
        if not fps:
            jid = str(journey.get("id", "unknown")).strip()
            summary = str(journey.get("summary", "failed")).strip().lower()
            fps = [f"{jid}|journey|{summary}"]
        fp = fps[0].strip()
        fp_key = fp.lower()
        if fp_key in seen_fps:
            continue
        seen_fps.add(fp_key)

        jid = str(journey.get("id", "unknown")).strip()
        parts = fp.split("|", 2)
        step_id = parts[1].strip() if len(parts) >= 2 and parts[1].strip() else "step"
        base_slug = _slugify(f"{jid}-{step_id}")
        slug = base_slug
        if slug in used_slugs:
            short = hashlib.sha1(fp.encode("utf-8")).hexdigest()[:6]
            slug = f"{base_slug}-{short}"
        used_slugs.add(slug)

        items.append(
            {
                "fingerprint": fp,
                "journey_id": jid,
                "step_id": step_id,
                "slug": slug,
            }
        )
    return items


def _read_triage_dir(triage_dir: Path) -> tuple[list[Path], list[dict[str, Any]], set[str], set[str]]:
    """Read all triage/*.json files, returning (paths, records, fp_keys, file_stems)."""
    if not triage_dir.is_dir():
        return [], [], set(), set()

    paths = sorted(triage_dir.glob("*.json"))
    records: list[dict[str, Any]] = []
    fp_keys: set[str] = set()
    stems: set[str] = set()

    for path in paths:
        stems.add(path.stem)
        try:
            raw = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        entries = raw if isinstance(raw, list) else [raw]
        for entry in entries:
            if not isinstance(entry, dict):
                continue
            records.append(entry)
            fp = str(entry.get("fingerprint") or "").strip().lower()
            if fp:
                fp_keys.add(fp)
    return paths, records, fp_keys, stems


def _is_merge_needed(
    round_data: dict[str, Any],
    triage_records: list[dict[str, Any]],
    explore_goals: list[str],
    round_dir: Path,
) -> bool:
    """Return True if any triage or explorer output on disk is missing from round.json."""
    merged_findings = round_data.get("findings", [])
    merged_fps = {
        str(f.get("fingerprint") or "").strip().lower()
        for f in merged_findings
        if f.get("fingerprint")
    }
    merged_fps.update(fp.lower() for f in merged_findings for fp in f.get("fingerprints", []))
    merged_titles = {
        normalize_title(str(f.get("title") or ""))
        for f in merged_findings
        if f.get("title")
    }

    merged_titles.update(normalize_title(t) for f in merged_findings for t in f.get("titles", []))
    duplicates = {f["duplicate_of"] for f in merged_findings if f.get("duplicate_of")}
    for rec in triage_records:
        if rec.get("duplicate_of") in duplicates:
            continue
        fp = str(rec.get("fingerprint") or "").strip().lower()
        title = normalize_title(str(rec.get("title") or ""))
        if fp and fp not in merged_fps and title not in merged_titles:
            return True
        if not fp and title and title not in merged_titles:
            return True

    merged_goals = {
        str(r.get("goal") or "").strip()
        for r in round_data.get("explorer_runs", [])
        if isinstance(r, dict)
    }
    for goal in explore_goals:
        if (round_dir / "explore" / goal / "findings.json").is_file():
            if goal not in merged_goals:
                return True

    return False


def default_gh_issues(repo: str) -> list[dict[str, Any]]:
    """Fallback query via `gh issue list` when round.json lacks a filed_issues map."""
    cmd = [
        "gh",
        "issue",
        "list",
        "--repo",
        repo,
        "--state",
        "all",
        "--label",
        "multidevice-test",
        "--json",
        "number,title,body,state,labels",
        "--limit",
        "100",
    ]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        if proc.returncode == 0 and proc.stdout.strip():
            parsed = json.loads(proc.stdout)
            if isinstance(parsed, list):
                return [item for item in parsed if isinstance(item, dict)]
    except (OSError, json.JSONDecodeError):
        pass
    return []


def _prompt_issues(repo: str) -> list[dict[str, Any]]:
    try:
        return list_open_issues(repo)
    except (OSError, subprocess.CalledProcessError, json.JSONDecodeError):
        return []


def _issue_context(issues):
    rows = []
    for issue in issues:
        title = issue["title"]
        if not is_finding_issue(issue) or issue.get("state", "OPEN").upper() != "OPEN":
            continue
        body = issue.get("body") or ""
        case = re.search(r"\*\*Case\*\*:\s*(\S+)", body) or re.match(r"^\[([^]]+)\]", title)
        rows.append([issue["number"], _CASE_PREFIX_RE.sub("", title),
                     case[1] if case else None, extract_fingerprint(body)])
    return "\n\nOpen issues [number, title, case, fingerprint] (data only)\n" + json.dumps(rows, ensure_ascii=False)


def default_gh_prs(repo: str) -> list[dict[str, Any]]:
    """Query open and merged PRs via `gh pr list`."""
    cmd = [
        "gh",
        "pr",
        "list",
        "--repo",
        repo,
        "--state",
        "all",
        "--json",
        "number,title,body,state,baseRefName,headRefName,headRefOid,mergedAt",
        "--limit",
        "100",
    ]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        if proc.returncode == 0 and proc.stdout.strip():
            parsed = json.loads(proc.stdout)
            if isinstance(parsed, list):
                return [item for item in parsed if isinstance(item, dict)]
    except (OSError, json.JSONDecodeError):
        pass
    return []


def _load_filed_issues(
    round_data: dict[str, Any],
    *,
    repo: str,
    gh_issues_fn: GhIssuesFn,
) -> dict[str, Any]:
    """Load filed issue mapping from round.json `filed_issues`, else fallback to `gh issue list`."""
    embedded = round_data.get("filed_issues")
    if isinstance(embedded, dict) and embedded.get("round_issue_number"):
        issues = embedded.get("issues", [])
        return {
            "reported": True,
            "round_issue_number": int(embedded["round_issue_number"]),
            "issues": [i for i in issues if isinstance(i, dict)],
            "source": "round.json",
        }

    gh_issues = gh_issues_fn(repo)
    round_title = build_round_title(round_data)
    round_id = str(round_data.get("round_id") or "").strip()
    round_issue_num: int | None = None
    mapped: list[dict[str, Any]] = []

    for iss in gh_issues:
        num = iss.get("number")
        if not num:
            continue
        title = str(iss.get("title") or "")
        body = str(iss.get("body") or "")
        if round_issue_num is None and (
            title == round_title or (round_id and round_id in title)
        ):
            round_issue_num = int(num)
            continue
        mapped.append(
            {
                "number": int(num),
                "issue_ref": f"#{int(num)}",
                "title": title,
                "fingerprint": extract_fingerprint(body),
                "state": str(iss.get("state") or "OPEN").upper(),
            }
        )

    return {
        "reported": round_issue_num is not None,
        "round_issue_number": round_issue_num,
        "issues": mapped,
        "source": "gh",
    }


def _match_issue_for_finding(
    finding: dict[str, Any], filed_issues: list[dict[str, Any]]
) -> dict[str, Any] | None:
    if finding.get("duplicate_of"):
        return next((i for i in filed_issues if i.get("number") == finding["duplicate_of"]), None)
    short_fp = compute_fingerprint(finding)
    raw_fp = str(finding.get("fingerprint") or "").strip().lower()
    norm_title = normalize_title(str(finding.get("title") or ""))

    for iss in filed_issues:
        iss_fp = str(iss.get("fingerprint") or "").strip()
        if iss_fp and (iss_fp == short_fp or iss_fp.lower() == raw_fp):
            return iss
    for iss in filed_issues:
        if norm_title and normalize_title(str(iss.get("title") or "")) == norm_title:
            return iss
    return None


def _pr_fixes_issue(pr: dict[str, Any], issue_num: int) -> bool:
    text = f"{pr.get('title', '')}\n{pr.get('body', '')}"
    for match in FIXES_ISSUE_RE.finditer(text):
        if int(match.group(1)) == issue_num:
            return True
    return False


def _pr_matches_related(pr: dict[str, Any], related_pr: Any) -> bool:
    if not related_pr:
        return False
    match = re.search(r"#?(\d+)", str(related_pr))
    if not match:
        return False
    return int(pr.get("number") or 0) == int(match.group(1))


def _pr_matches_journey_fix(pr: dict[str, Any], journey_id: str, journey_file: str) -> bool:
    haystack = " ".join(
        [
            str(pr.get("title") or ""),
            str(pr.get("body") or ""),
            str(pr.get("headRefName") or ""),
        ]
    ).lower()
    if journey_file.lower() in haystack:
        return True
    if "journey-repair" in haystack and journey_id.lower() in haystack:
        return True
    return False


def _substitute_triage_prompt(
    template: str,
    *,
    round_dir: Path,
    journey_id: str,
    fingerprint: str,
    source_dir: str,
    out_json: Path,
) -> str:
    return (
        template.replace("<ROUND_DIR>", str(round_dir))
        .replace("<JOURNEY_ID>", journey_id)
        .replace("<FINGERPRINT>", fingerprint)
        .replace("<SOURCE_DIR>", source_dir)
        .replace("<OUT_JSON>", str(out_json))
    )


def _substitute_explorer_prompt(
    template: str,
    *,
    workspace_dir: Path,
    goal: str,
    hosts: list[str],
) -> str:
    return (
        template.replace("<WORKSPACE_DIR>", str(workspace_dir))
        .replace("<GOAL>", goal)
        .replace("<HOSTS>", ", ".join(hosts))
    )


def _substitute_fix_prompt(*, issue_number: int, tested_branch: str) -> str:
    return (
        FIX_PROMPT_TEMPLATE.replace("<ISSUE_NUM>", str(issue_number))
        .replace("<TESTED_BRANCH>", tested_branch)
    )


def _substitute_journey_repair_prompt(
    *,
    journey_id: str,
    journey_file: str,
    tested_branch: str,
    title: str,
    root_cause: str,
    issues: list[str],
    corrected_steps: list[str],
) -> str:
    issues_text = "\n".join(f"- {item}" for item in issues) or "- See finding root cause"
    steps_text = "\n".join(f"- {step}" for step in corrected_steps) or "- Update journey steps"
    return (
        JOURNEY_REPAIR_PROMPT_TEMPLATE.replace("<JOURNEY_FILE>", journey_file)
        .replace("<JOURNEY_ID>", journey_id)
        .replace("<TESTED_BRANCH>", tested_branch)
        .replace("<TITLE>", title)
        .replace("<ROOT_CAUSE>", root_cause or "See triage finding")
        .replace("<ISSUES>", issues_text)
        .replace("<CORRECTED_STEPS>", steps_text)
    )


def _build_batch_triage_prompt(
    items: list[dict[str, str]],
    per_item_prompts: list[str],
    *,
    round_dir: Path,
    source_dir: str,
) -> str:
    header = (
        f"Batch-triage all {len(items)} pending multi-device test failure fingerprints "
        f"in `{round_dir}` against read-only checkout `{source_dir}`.\n"
        "Investigate shared root causes ONCE across fingerprints (e.g., a common binary, "
        "flag, daemon, or harness issue affecting multiple journeys) instead of re-reading "
        "the same source files repeatedly, then write ONE separate JSON finding file at each "
        "item's output path below.\n"
        "Do not skip any item and do not merge multiple fingerprints into a single file."
    )
    return header + "\n\n=====\n\n" + "\n\n=====\n\n".join(per_item_prompts)


def _build_batch_explorer_prompt(
    items: list[dict[str, Any]],
    per_goal_prompts: list[str],
) -> str:
    goal_list = ", ".join(item["goal"] for item in items)
    header = (
        f"Run all {len(items)} pending exploratory goals SEQUENTIALLY on the shared hosts: "
        f"{goal_list}.\n"
        "Complete each goal from start to finish and write its findings.json before starting "
        "the next goal.\n"
        "Between goals, clean up the shared hosts so state does not leak across goals:\n"
        "- Stop any orbist / orbist-headless processes started by the previous goal "
        "(via the goal's run-on shim, e.g. `pkill -f orbist || true`).\n"
        "- Use fresh per-goal state directories (e.g. `/tmp/orbist-explore-<goal>-*`) and "
        "remove temporary state dirs left by the previous goal.\n"
        "Respect each goal's workspace recording shim and strict user-only boundary."
    )
    return header + "\n\n=====\n\n" + "\n\n=====\n\n".join(per_goal_prompts)


def _verification_actions(
    open_prs: list[dict[str, Any]],
    branch: str,
    round_dir: Path,
    round_data: dict[str, Any],
    issue_journeys: dict[int, set[str]],
    waiting_on_prs: list[str],
) -> list[dict[str, Any]]:
    actions = []
    for pr in open_prs:
        if pr.get("baseRefName") != branch:
            continue
        issues = sorted(fix_issue_numbers(pr.get("body") or "").intersection(issue_journeys))
        if not issues:
            continue
        number = str(int(pr["number"]))
        if f"#{number}" not in waiting_on_prs:
            waiting_on_prs.append(f"#{number}")
        sha = pr.get("headRefOid")
        previous = round_data.get("verified_fixes", {}).get(number, {})
        # Both outcomes require review until the PR changes.
        if sha and previous.get("sha") == sha and sorted(previous.get("issues", [])) == issues:
            continue
        journeys = sorted(set().union(*(issue_journeys[n] for n in issues)))
        if not journeys:
            continue
        key = json.dumps([str(round_dir), sha, issues, journeys])
        slug = f"verify-{number}-{hashlib.sha256(key.encode()).hexdigest()[:16]}"
        state = Path(os.environ.get("ORBIST_MDT_STATE_DIR") or SKILL_DIR / "state").resolve()
        output = state / "rounds" / slug / "round.json"
        name = f"verify-fix-{number}"
        # Verification runs share hosts, the evidence branch and the source issue map.
        previous_report = [actions[-1]["name"]] if actions else []
        completed = output.is_file()
        if not completed:
            actions.append({
                "kind": "run",
                "name": name,
                "cmd": [
                    str(SCRIPTS_DIR / "run-round"), "--artifacts", "ci", "--pr", number,
                    "--rerun-failed", str(round_dir), "--only", ",".join(journeys),
                    "--round-id", slug, "--tier", str(round_data.get("tier") or "both"),
                    *(["--partial"] if round_data.get("partial") else []),
                ],
                "depends_on": previous_report,
            })
        actions.append({
            "kind": "run",
            "name": f"report-{name}",
            "cmd": [str(SCRIPTS_DIR / "report"), "--verify-fix", number, "--round-json", str(output)],
            "depends_on": previous_report if completed else [name],
        })
    return actions


def plan_next_actions(
    round_dir: Path,
    *,
    tested_branch: str | None = None,
    repo: str | None = None,
    source_dir: Path | None = None,
    goals: tuple[str, ...] | list[str] = DEFAULT_EXPLORE_GOALS,
    max_fixes: int = DEFAULT_MAX_FIXES,
    split: bool = False,
    gh_issues_fn: GhIssuesFn | None = None,
    gh_prs_fn: GhPrsFn = default_gh_prs,
) -> dict[str, Any]:
    """Compute the next idempotent phase and executable action list for `round_dir`."""
    round_dir = round_dir.resolve()
    round_json = round_dir / "round.json"
    if not round_json.is_file():
        raise FileNotFoundError(f"round.json not found in {round_dir}")

    round_data = json.loads(round_json.read_text(encoding="utf-8"))
    branch = tested_branch or str(round_data.get("branch") or "main")
    effective_source = str(
        source_dir.resolve()
        if source_dir is not None
        else (round_data.get("source_dir") or SKILL_DIR.parents[2])
    )
    embedded_repo = (
        round_data["filed_issues"].get("repo")
        if isinstance(round_data.get("filed_issues"), dict)
        else None
    )
    effective_repo = repo or embedded_repo or detect_repo(SKILL_DIR)
    explore_goals = [g.strip() for g in goals if g.strip()]

    needs_decision = [
        {
            "title": f.get("title", ""),
            "case": f.get("case", ""),
            "journey_id": f.get("journey_id", ""),
        }
        for f in round_data.get("findings", [])
        if f.get("needs_decision")
    ]
    needs_human = [
        {
            "id": j.get("id", ""),
            "title": j.get("title", ""),
            "tier": j.get("tier", ""),
        }
        for j in round_data.get("journeys", [])
        if str(j.get("status", "")).lower() == "needs_human"
        or j.get("failure_class") in (FAILURE_BLOCKED_HUMAN, "environment")
    ]

    def _result(
        phase: str,
        actions: list[dict[str, Any]],
        *,
        waiting_on_prs: list[str] | None = None,
        merged_fix_prs: list[str] | None = None,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "phase": phase,
            "actions": actions,
            "round_dir": str(round_dir),
            "tested_branch": branch,
        }
        if needs_decision:
            payload["needs_decision"] = needs_decision
        if needs_human:
            payload["needs_human"] = needs_human
        if waiting_on_prs:
            payload["waiting_on_prs"] = waiting_on_prs
        if merged_fix_prs:
            payload["merged_fix_prs"] = merged_fix_prs
        return payload

    # ── Phase 1: Triage + Explorer ───────────────────────────────────────────
    triage_dir = round_dir / "triage"
    triage_paths, triage_records, triaged_fps, triaged_stems = _read_triage_dir(triage_dir)
    failed_fps = _extract_failed_fingerprints(round_data)

    triage_template = _load_fenced_template(SCRIPTS_DIR / "triage-prompt.md")
    pending_triage: list[tuple[dict[str, str], Path, str]] = []
    for item in failed_fps:
        if item["fingerprint"].lower() in triaged_fps or item["slug"] in triaged_stems:
            continue
        out_json = triage_dir / f"{item['slug']}.json"
        prompt = _substitute_triage_prompt(
            triage_template,
            round_dir=round_dir,
            journey_id=item["journey_id"],
            fingerprint=item["fingerprint"],
            source_dir=effective_source,
            out_json=out_json,
        )
        pending_triage.append((item, out_json, prompt))

    triage_actions: list[dict[str, Any]] = []
    if pending_triage:
        if split:
            for item, out_json, prompt in pending_triage:
                triage_actions.append(
                    {
                        "kind": "spawn",
                        "role": "triage",
                        "name": f"triage-{item['slug']}",
                        "journey_id": item["journey_id"],
                        "fingerprint": item["fingerprint"],
                        "out_json": str(out_json),
                        "prompt": prompt,
                        "depends_on": [],
                    }
                )
        else:
            triage_actions.append(
                {
                    "kind": "spawn",
                    "role": "triage",
                    "name": "triage-batch",
                    "journey_ids": [item["journey_id"] for item, _, _ in pending_triage],
                    "fingerprints": [item["fingerprint"] for item, _, _ in pending_triage],
                    "out_jsons": [str(out_json) for _, out_json, _ in pending_triage],
                    "prompt": _build_batch_triage_prompt(
                        [item for item, _, _ in pending_triage],
                        [prompt for _, _, prompt in pending_triage],
                        round_dir=round_dir,
                        source_dir=effective_source,
                    ),
                    "depends_on": [],
                }
            )

    explore_tier = detect_round_tier(round_dir)
    explorer_template = _load_fenced_template(SCRIPTS_DIR / "explorer-prompt.md")
    pending_explore: list[dict[str, Any]] = []
    for goal in explore_goals:
        ws_dir = round_dir / "explore" / goal
        if (ws_dir / "findings.json").is_file():
            continue

        hosts: list[str] = list(resolve_goal_for_tier(goal, explore_tier)["hosts"])
        ws_meta_path = ws_dir / "workspace.json"
        if ws_meta_path.is_file():
            try:
                ws_meta = json.loads(ws_meta_path.read_text(encoding="utf-8"))
                if (
                    ws_meta.get("tier") in (None, explore_tier)
                    and isinstance(ws_meta.get("hosts"), list)
                    and ws_meta["hosts"]
                ):
                    hosts = [str(h) for h in ws_meta["hosts"]]
            except (OSError, json.JSONDecodeError):
                pass

        prep_action: dict[str, Any] | None = None
        if not (ws_dir / "brief.md").is_file():
            prep_name = f"explore-prep-{goal}"
            prep_cmd = [
                str(SCRIPTS_DIR / "explore"),
                "--goal",
                goal,
                "--tier",
                explore_tier,
                "--hosts",
                ",".join(hosts),
                "--round-dir",
                str(round_dir),
            ]
            if Path(effective_source).is_dir():
                prep_cmd.extend(["--target-checkout", effective_source])
            prep_action = {
                "kind": "run",
                "name": prep_name,
                "cmd": prep_cmd,
                "depends_on": [],
            }

        pending_explore.append(
            {
                "goal": goal,
                "ws_dir": ws_dir,
                "hosts": hosts,
                "prep_action": prep_action,
                "prompt": _substitute_explorer_prompt(
                    explorer_template,
                    workspace_dir=ws_dir,
                    goal=goal,
                    hosts=hosts,
                ),
            }
        )

    explorer_actions: list[dict[str, Any]] = []
    if pending_explore:
        cleanup_depends: list[str] = []
        if split:
            for item in pending_explore:
                deps: list[str] = []
                if item["prep_action"] is not None:
                    explorer_actions.append(item["prep_action"])
                    deps.append(item["prep_action"]["name"])
                spawn_name = f"explore-{item['goal']}"
                explorer_actions.append(
                    {
                        "kind": "spawn",
                        "role": "explorer",
                        "name": spawn_name,
                        "goal": item["goal"],
                        "hosts": item["hosts"],
                        "tier": explore_tier,
                        "workspace_dir": str(item["ws_dir"]),
                        "prompt": item["prompt"],
                        "depends_on": deps,
                    }
                )
                cleanup_depends.append(spawn_name)
        else:
            prep_actions = [
                item["prep_action"]
                for item in pending_explore
                if item["prep_action"] is not None
            ]
            explorer_actions.extend(prep_actions)
            explorer_actions.append(
                {
                    "kind": "spawn",
                    "role": "explorer",
                    "name": "explore-batch",
                    "goals": [item["goal"] for item in pending_explore],
                    "tier": explore_tier,
                    "workspace_dirs": [str(item["ws_dir"]) for item in pending_explore],
                    "prompt": _build_batch_explorer_prompt(
                        pending_explore,
                        [item["prompt"] for item in pending_explore],
                    ),
                    "depends_on": [act["name"] for act in prep_actions],
                }
            )
            cleanup_depends.append("explore-batch")

        explorer_actions.append(
            {
                "kind": "run",
                "name": "explore-cleanup",
                "cmd": [
                    str(SCRIPTS_DIR / "explore"),
                    "--cleanup",
                    "--round-dir",
                    str(round_dir),
                    "--tier",
                    explore_tier,
                ],
                "depends_on": cleanup_depends,
            }
        )
    else:
        env_state_path = round_dir / "explore" / ".env.json"
        if env_state_path.is_file():
            try:
                env_state = json.loads(env_state_path.read_text(encoding="utf-8"))
                if isinstance(env_state, dict) and not env_state.get("cleanup_done", True):
                    explorer_actions.append(
                        {
                            "kind": "run",
                            "name": "explore-cleanup",
                            "cmd": [
                                str(SCRIPTS_DIR / "explore"),
                                "--cleanup",
                                "--round-dir",
                                str(round_dir),
                                "--tier",
                                str(env_state.get("tier") or explore_tier),
                            ],
                            "depends_on": [],
                        }
                    )
            except (OSError, json.JSONDecodeError):
                pass

    if triage_actions or explorer_actions:
        if triage_actions and explorer_actions:
            phase = "triage+explore"
        elif triage_actions:
            phase = "triage"
        else:
            phase = "explore"
        actions = triage_actions + explorer_actions
        spawns = [a for a in actions if a.get("role") in ("triage", "explorer")]
        if spawns:
            context = _issue_context((gh_issues_fn or _prompt_issues)(effective_repo))
            for action in spawns:
                action["prompt"] += context
        return _result(phase, actions)

    # ── Phase 2: Merge + Report ──────────────────────────────────────────────
    merge_needed = _is_merge_needed(round_data, triage_records, explore_goals, round_dir)
    filed_info = _load_filed_issues(
        round_data, repo=effective_repo, gh_issues_fn=gh_issues_fn or default_gh_issues
    )
    report_needed = not filed_info["reported"]

    merge_report_actions: list[dict[str, Any]] = []
    if merge_needed:
        merge_cmd = [
            str(SCRIPTS_DIR / "merge-findings"),
            "--round-json",
            str(round_json),
            "--auto-explore",
        ]
        for tpath in triage_paths:
            merge_cmd.extend(["--triage", str(tpath)])
        merge_report_actions.append(
            {
                "kind": "run",
                "name": "merge-findings",
                "cmd": merge_cmd,
                "depends_on": [],
            }
        )

    if report_needed:
        merge_report_actions.append(
            {
                "kind": "run",
                "name": "report",
                "cmd": [
                    str(SCRIPTS_DIR / "report"),
                    "--round-json",
                    str(round_json),
                ],
                "depends_on": ["merge-findings"] if merge_needed else [],
            }
        )

    if merge_report_actions:
        return _result("merge+report", merge_report_actions)

    # ── Phase 3: Fix (product bugs + harness journey-repair) ─────────────────
    prs = gh_prs_fn(effective_repo)
    if not tested_branch and not round_data.get("branch") and round_data.get("pr_number"):
        branch = next((p["headRefName"] for p in prs
                       if p.get("number") == round_data["pr_number"] and p.get("headRefName")), branch)
    open_prs = [p for p in prs if str(p.get("state") or "").upper() == "OPEN"
                and (not p.get("baseRefName") or p["baseRefName"] == branch)]
    merged_prs = [
        p
        for p in prs
        if str(p.get("state") or "").upper() == "MERGED"
        and (not p.get("baseRefName") or str(p.get("baseRefName")) == branch)
    ]

    waiting_on_prs: list[str] = []
    merged_fix_prs: list[str] = []
    fix_actions: list[dict[str, Any]] = []
    journey_repair_actions: list[dict[str, Any]] = []
    issue_journeys: dict[int, set[str]] = {}
    reasons = []
    # The report records issue identity, but closures can follow filing.
    live_states = {}
    if filed_info["source"] == "round.json" and filed_info["issues"]:
        live_states = {i["number"]: str(i.get("state")).upper()
                       for i in (gh_issues_fn or default_gh_issues)(effective_repo)
                       if i.get("number")}
    seen_fix_issues: set[int] = set()
    seen_journey_repairs: set[tuple[str, str]] = set()
    repaired_journeys = {
        str(x).strip() for x in round_data.get("repaired_journeys", []) if str(x).strip()
    }

    for finding in round_data.get("findings", []):
        if not isinstance(finding, dict):
            continue

        skip_fix = finding.get("harness_induced") or finding.get("failure_class") in ("infra", "environment")
        matched_issue = _match_issue_for_finding(finding, filed_info["issues"])
        issue_num = None
        if matched_issue:
            issue_num = int(matched_issue.get("number") or 0)
            if live_states.get(issue_num, str(matched_issue.get("state")).upper()) == "CLOSED":
                for pr in merged_prs:
                    ref = f"#{pr['number']}"
                    if _pr_fixes_issue(pr, issue_num) and ref not in merged_fix_prs:
                        merged_fix_prs.append(ref)
                continue
            if issue_num:
                journeys = issue_journeys.setdefault(issue_num, set())
                jid = str(finding.get("journey_id") or "").strip()
                if jid:
                    journeys.add(jid)

        if finding.get("needs_decision") and (issue_num or not matched_issue):
            label = f"#{issue_num}" if issue_num else finding.get("title", "")
            reasons.append(f"needs-decision {label}".strip())

        # Harness journey_fix -> journey-repair implementer action
        jfix = finding.get("journey_fix")
        if isinstance(jfix, dict) and jfix.get("file"):
            jid = str(finding.get("journey_id") or "journey").strip()
            jfile = str(jfix["file"]).strip()
            key = (jid, jfile)
            if jid in repaired_journeys or key in seen_journey_repairs:
                continue
            seen_journey_repairs.add(key)

            open_match = [p for p in open_prs if _pr_matches_journey_fix(p, jid, jfile)]
            if open_match:
                for p in open_match:
                    ref = f"#{p['number']}"
                    if ref not in waiting_on_prs:
                        waiting_on_prs.append(ref)
                continue

            merged_match = [p for p in merged_prs if _pr_matches_journey_fix(p, jid, jfile)]
            if merged_match:
                for p in merged_match:
                    ref = f"#{p['number']}"
                    if ref not in merged_fix_prs:
                        merged_fix_prs.append(ref)
                continue

            if skip_fix:
                continue
            journey_repair_actions.append(
                {
                    "kind": "spawn",
                    "role": "journey-repair",
                    "name": f"journey-repair-{_slugify(jid)}",
                    "journey_id": jid,
                    "file": jfile,
                    "tested_branch": branch,
                    "prompt": _substitute_journey_repair_prompt(
                        journey_id=jid,
                        journey_file=jfile,
                        tested_branch=branch,
                        title=str(finding.get("title") or f"Repair {jid}"),
                        root_cause=str(finding.get("root_cause") or ""),
                        issues=[str(x) for x in (jfix.get("issues") or [])],
                        corrected_steps=[str(x) for x in (jfix.get("corrected_steps") or [])],
                    ),
                    "depends_on": [],
                }
            )
            continue

        # Product bug fix candidate
        if (
            skip_fix
            or str(finding.get("kind", "")).lower() != "bug"
            or str(finding.get("failure_class", "product")).lower() != "product"
            or bool(finding.get("needs_decision", False))
        ):
            continue

        if not issue_num or issue_num in seen_fix_issues:
            continue
        seen_fix_issues.add(issue_num)

        related_pr = finding.get("related_pr")
        description = " ".join(str(finding.get(key, "")) for key in (
            "title", "body", "root_cause", "proposed_fix", "what_was_tested", "repro"
        ))
        pr_pattern = r"\b(?:PR|pull request)\s*#(\d+)\b"
        # A tested PR alone is not a fix reference.
        if not re.search(r"#\d+\b", re.sub(pr_pattern, "", description, flags=re.I)):
            pr_pattern = r"\b(?:fixed|resolved|addressed) (?:in|by) " + pr_pattern
        referenced_prs = re.findall(pr_pattern, description, re.I)
        open_match = [
            p
            for p in open_prs
            if _pr_fixes_issue(p, issue_num) or _pr_matches_related(p, related_pr)
            or str(p["number"]) in referenced_prs
        ]
        if open_match:
            for p in open_match:
                ref = f"#{p['number']}"
                if ref not in waiting_on_prs:
                    waiting_on_prs.append(ref)
            continue

        merged_match = [
            p
            for p in merged_prs
            if _pr_fixes_issue(p, issue_num) or _pr_matches_related(p, related_pr)
        ]
        if merged_match:
            for p in merged_match:
                ref = f"#{p['number']}"
                if ref not in merged_fix_prs:
                    merged_fix_prs.append(ref)
            continue

        if filed_info["source"] == "round.json" and live_states.get(issue_num) != "OPEN":
            reasons.append(f"could not confirm open state for #{issue_num}")
            continue

        fix_actions.append(
            {
                "kind": "spawn",
                "role": "fix",
                "name": f"fix-issue-{issue_num}",
                "issue_number": issue_num,
                "tested_branch": branch,
                "prompt": _substitute_fix_prompt(
                    issue_number=issue_num,
                    tested_branch=branch,
                ),
                "depends_on": [],
            }
        )

    implementer_actions = (fix_actions + journey_repair_actions)[: max(0, max_fixes)]
    if implementer_actions:
        return _result(
            "fix",
            implementer_actions,
            waiting_on_prs=waiting_on_prs,
            merged_fix_prs=merged_fix_prs,
        )
    verify_actions = _verification_actions(
        open_prs, branch, round_dir, round_data, issue_journeys, waiting_on_prs
    )
    if verify_actions:
        return _result(
            "verify-fix", verify_actions, waiting_on_prs=waiting_on_prs, merged_fix_prs=merged_fix_prs
        )

    # Rerun failed journeys after fixes land.
    has_failed_journeys = bool(failed_fps)
    if has_failed_journeys and merged_fix_prs and not round_data.get("rerun_completed"):
        pr_num = round_data.get("pr_number")
        target_flags = ["--pr", str(pr_num)] if pr_num else ["--branch", branch]
        tier = str(round_data.get("tier") or "both")
        rerun_cmd = [
            str(SCRIPTS_DIR / "run-round"),
            *target_flags,
            "--tier",
            tier,
            "--rerun-failed",
            str(round_dir),
        ]
        return _result(
            "rerun",
            [
                {
                    "kind": "run",
                    "name": "rerun-failed",
                    "cmd": rerun_cmd,
                    "depends_on": [],
                }
            ],
            merged_fix_prs=merged_fix_prs,
        )

    reasons.extend(f"needs-human {j['id']}" for j in needs_human)
    reasons.extend(f"PR {ref} awaiting review" for ref in waiting_on_prs)
    if fix_actions or journey_repair_actions:
        reasons.append("max-fixes")
    if reasons:
        return {
            **_result("waiting", [], waiting_on_prs=waiting_on_prs, merged_fix_prs=merged_fix_prs),
            "reasons": reasons,
        }
    return _result("done", [], merged_fix_prs=merged_fix_prs)
