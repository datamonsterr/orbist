"""GitHub reporting, sub-issue linking, fingerprint dedupe, and secret redaction."""

from __future__ import annotations

import hashlib
import html
import shlex
import json
import re
import subprocess
from typing import Any

from .budgets import FAILURE_INFRA, FAILURE_PRODUCT
from .redaction import redact_structure, redact_text

PARENT_ISSUE_TITLE = "Manual multi-device test"
FINGERPRINT_COMMENT_RE = re.compile(
    r"<!--\s*multidevice-test-fingerprint:\s*([a-f0-9]{16})\s*-->"
)

DEFAULT_LABEL_COLORS: dict[str, str] = {
    "bug": "d73a4a",
    "ux": "a2eeef",
    "docs": "0075ca",
    "needs-decision": "fbca04",
    "partial": "d4c5f9",
    "multidevice-test": "0e8a16",
}


def compute_fingerprint(finding: dict[str, Any]) -> str:
    """Compute a stable 16-hex-char dedupe fingerprint for a finding."""
    if finding.get("fingerprint"):
        return str(finding["fingerprint"])[:16]
    parts = [
        str(finding.get("kind", "bug")).lower().strip(),
        str(finding.get("case", "")).upper().strip(),
        str(finding.get("journey_id", "")).upper().strip(),
        str(finding.get("root_cause", finding.get("title", ""))).lower().strip(),
    ]
    digest = hashlib.sha256("|".join(parts).encode("utf-8")).hexdigest()
    return digest[:16]


def extract_fingerprint(body: str) -> str | None:
    """Extract the HTML comment fingerprint from an issue body, if present."""
    match = FINGERPRINT_COMMENT_RE.search(body or "")
    return match.group(1) if match else None


def build_round_title(round_data: dict[str, Any]) -> str:
    """Build the round sub-issue title: `Round YYYY-MM-DD @ <sha> (PR #N)`."""
    date_str = str(round_data.get("date", "unknown-date"))
    sha = str(round_data.get("sha", "unknown"))[:7]
    pr_number = round_data.get("pr_number")
    branch = round_data.get("branch", "unknown")
    target = f"PR #{pr_number}" if pr_number else str(branch)
    partial_tag = " [partial]" if round_data.get("partial") else ""
    return f"Round {date_str} @ {sha} ({target}){partial_tag}"


BODY_LIMIT = 65_536
SECTIONS = ("Failed", "Blocked / infra", "Passed", "Not implemented / stale")


def _body(lines, canaries):
    """Reserve space for links, headings and fingerprints before allocating excerpts."""
    clean = [redact_text(line, canaries) for line in lines]
    for limit in (4000, 1500, 500, 200, 80, 32):
        body = "\n".join(
            line if len(line) <= limit or line.startswith(("[", "![", "#", "<", "**"))
            else "…" + line[-limit:] for line in clean
        )
        if len(body) <= BODY_LIMIT:
            return body
    # Exceptional rounds with more steps than fit even without stream excerpts.
    essential = list(dict.fromkeys(line for line in clean if line.startswith(
        ("## ", "### ", "[", "![", "<!--", "Issues "))))
    body = "\n".join(["Excerpts omitted due to GitHub's issue size limit.", *essential])
    if len(body) > BODY_LIMIT:
        raise ValueError("Evidence links alone exceed GitHub's issue size limit")
    return body


def _step_input_lines(step, journey, *, include_heading=True):
    inputs = step.get("input", {})
    output = step.get("output", step.get("result", step))
    argv = inputs.get("argv") or step.get("command") or (
        output.get("cmd") if isinstance(output, dict) else None
    )
    if isinstance(argv, list):
        argv = shlex.join(argv)
    if not argv:
        if step.get("action") == "install" and isinstance(output, dict) and output.get("manifest_url"):
            argv = f"hosts/install {step.get('host')} {output['manifest_url']}"
        elif step.get("action") == "exec":
            argv = "(command not recorded)"
        else:
            argv = step.get("action", "unknown")
    host = inputs.get("host", step.get("host", "unknown"))
    context = [f"host={host}", f"coordinator={inputs.get('coordinator', journey.get('coordinator', '?'))}"]
    for key in ("os", "user", "cwd", "timestamp", "timeout_seconds", "rotation", "env_keys"):
        if key in inputs:
            context.append(f"{key}={inputs[key]}")
    lines = ["**Input context**"] if include_heading else []
    lines.extend([" · ".join(context), "```sh", str(argv), "```"])
    return lines


def _step_output_lines(step, *, include_heading=True):
    output = step.get("output", step.get("result", step))
    rc = output.get("exit_code")
    if rc is None:
        match = re.search(r"exit (\d+)", step.get("reason", ""))
        rc = match[1] if match else 0 if step.get("status") == "pass" else "unknown"
    elapsed = output.get("duration_seconds", step.get("elapsed_seconds", "?"))
    header = f"**Output evidence** · exit {rc} · {elapsed}s" if include_heading else f"exit {rc} · {elapsed}s"
    lines = [header]
    for check in output.get("assertions", []):
        lines.append(f"- {check['rule']} {check.get('expected', '')!r} — {check['why']}")
    for stream in ("stdout", "stderr"):
        value = output.get(stream + "_tail", output.get(stream, ""))
        if value:
            lines.extend([stream, "```text", value.rstrip().replace("```", "``\u200b`"), "```"])
    if step.get("reason") and step["reason"] != "ok" and not output.get("stderr_tail", output.get("stderr")):
        lines.append(step["reason"])
    lines.extend(step.get("links", []))
    return lines


def _step_lines(step, journey):
    return [
        "",
        f"**{step.get('step_id', '?')}** · {step.get('status', '?')}",
        *_step_input_lines(step, journey),
        *_step_output_lines(step),
    ]


def _normalize_explorer_goals(round_data):
    raw = round_data.get("explorer") if round_data.get("explorer") is not None else round_data.get("explore")
    goals = []
    if isinstance(raw, dict):
        for goal_id, item in raw.items():
            if isinstance(item, dict):
                goals.append(dict(item, goal=str(item.get("goal") or item.get("id") or goal_id)))
    elif isinstance(raw, list):
        for idx, item in enumerate(raw):
            if isinstance(item, dict):
                goals.append(dict(item, goal=str(item.get("goal") or item.get("id") or f"goal-{idx + 1}")))
    return goals


def _explorer_lines(goal):
    hosts = goal.get("hosts")
    host_str = ", ".join(hosts) if isinstance(hosts, list) else str(hosts or "unspecified")
    context = [f"mode=explorer", f"goal={goal['goal']}", f"hosts={host_str}"]
    if goal.get("tier"):
        context.append(f"tier={goal['tier']}")
    lines = [
        "",
        "**Input context**",
        " · ".join(context),
        f"**Output evidence** · status {goal.get('status', 'unknown')} · "
        f"{goal.get('steps_taken', '?')} steps · {goal.get('time_to_goal_s', '?')}s",
    ]
    for item in goal.get("friction", []):
        if isinstance(item, dict):
            sev = item.get("severity", "info")
            kind = item.get("kind", "ux")
            title = item.get("title", "Untitled friction")
            detail = item.get("what_happened", "")
            expected = item.get("expected", "")
            line = f"- [{kind}/{sev}] {title}"
            if detail:
                line += f": {detail}"
            if expected:
                line += f" (expected: {expected})"
            lines.append(line)
    if goal.get("transcript") and not goal.get("links"):
        lines.append(f"Transcript: `{goal['transcript']}`")
    lines.extend(goal.get("links", []))
    return lines


def _section(journey, refs):
    status = journey.get("status")
    if status in ("not-implemented", "stale"):
        return SECTIONS[3]
    if status in ("pass", "passed"):
        return SECTIONS[2]
    if refs or (status in ("fail", "failed") and not _is_infra(journey)):
        return SECTIONS[0]
    return SECTIONS[1]


def build_round_body(round_data, canaries, actions=()):
    sections = {key: [] for key in SECTIONS}
    passed_steps = []
    for j in round_data.get("journeys", []):
        refs = [a["issue_ref"] for a in actions if a["journey_id"] == j["id"]
                and (not a.get("tier") or a["tier"] == j.get("tier"))]
        section = _section(j, refs)
        steps = j.get("steps", [])
        if section != "Passed":
            passed = [s for s in steps if s.get("status") == "pass"]
            if passed:
                passed_steps.append(("journey", j, passed, []))
            steps = [s for s in steps if s.get("status") != "pass"]
        sections[section].append(("journey", j, steps, refs))

    explorer_counts = {key: 0 for key in SECTIONS[:3]}
    for goal in _normalize_explorer_goals(round_data):
        refs = [a["issue_ref"] for a in actions if a.get("goal") == goal["goal"]
                or a.get("journey_id") == goal["goal"]]
        status = goal.get("status", "blocked")
        if status in ("pass", "passed"):
            section = SECTIONS[2]
        elif refs or status in ("fail", "failed"):
            section = SECTIONS[0]
        else:
            section = SECTIONS[1]
        explorer_counts[section] += 1
        sections[section].append(("explorer", goal, [], refs))

    pr_num = round_data.get("pr_number")
    branch = round_data.get("branch")
    target = f"PR #{pr_num}" + (f" (`{branch}`)" if branch else "") if pr_num else f"`{branch or 'PR head'}`"
    lines = [f"## {build_round_title(round_data)}", "",
             f"- **Target**: {target} @ `{round_data.get('sha')}`",
             f"- **Tier**: {round_data.get('tier')} · **Coordinator**: {round_data.get('coordinator')}",
             f"- **Partial**: {'yes' if round_data.get('partial') else 'no'} · **Overall result**: {round_data.get('overall_result')}",
             "- **Journeys**: " + " · ".join(
                 f"{key} {sum(1 for kind, *_ in items if kind == 'journey')}" for key, items in sections.items()
             )]
    if any(explorer_counts.values()):
        lines.append("- **Explorer**: " + " · ".join(f"{key} {count}" for key, count in explorer_counts.items()))
    if round_data.get("budget_stop_reason"):
        lines.append(f"- **Budget stop**: {round_data['budget_stop_reason']}")
    for key, items in sections.items():
        lines.extend(["", "### " + key])
        render_items = list(items) + (passed_steps if key == "Passed" else [])
        if not render_items:
            lines.append("None")
        for kind, entry, steps, refs in render_items:
            if kind == "explorer":
                title = f"Explorer: {entry['goal']} · {entry.get('status', 'unknown')} · {entry.get('steps_taken', '?')} steps"
                if key == "Passed":
                    lines.extend(["", f"<details><summary>{html.escape(title)}</summary>", ""])
                else:
                    lines.extend(["", "#### " + title])
                if refs:
                    lines.append("Issues " + ", ".join(refs))
                lines.extend(_explorer_lines(entry))
                if key == "Passed":
                    lines.extend(["", "</details>"])
                continue
            j = entry
            title = f"{j['id']} {j.get('title', '')} · {', '.join(j.get('spec_cases', []))} · {j.get('tier', '-')} · {j.get('coordinator', '-')}"
            if key == "Passed":
                if j.get("status") not in ("pass", "passed"):
                    title += " (passed steps only)"
                lines.extend(["", f"<details><summary>{html.escape(title)}</summary>", ""])
            else:
                lines.extend(["", "#### " + title])
            if refs:
                lines.append("Issues " + ", ".join(refs))
            if not steps or key != "Passed":
                lines.append(j.get("summary", ""))
            for step in steps:
                lines.extend(_step_lines(step, j))
            if key == "Passed":
                lines.extend(["", "</details>"])
    return _body(lines, canaries)


def _finding_steps(finding, journey):
    """Select only the steps referenced by `finding` (default: the failing step)."""
    steps = list(journey.get("steps", []))
    if not steps:
        return []
    evidence_steps = finding.get("evidence_steps")
    if isinstance(evidence_steps, list) and evidence_steps:
        wanted = {str(s) for s in evidence_steps}
        return [s for s in steps if s.get("step_id") in wanted]
    if finding.get("step_id"):
        matched = [s for s in steps if s.get("step_id") == finding["step_id"]]
        if matched:
            return matched
    failed = [s for s in steps if s.get("status") not in ("pass", "passed")]
    return failed if failed else steps[-1:]


def build_finding_body(finding, canaries, matches=(), prefix=""):
    fp = compute_fingerprint(finding)
    evidence = finding.get("evidence", [])
    if isinstance(evidence, list):
        evidence = "\n".join(map(str, evidence))
    lines = []
    if prefix:
        lines.append(prefix)
    lines.append(f"**Case**: {finding.get('case', 'unknown')}")
    if finding.get("journey_id"):
        lines.append(f"**Journey**: {finding['journey_id']}")
    elif finding.get("goal"):
        lines.append(f"**Explorer goal**: {finding['goal']}")
    else:
        lines.append("**Journey**: unknown")
    tested = [str(finding.get("what_was_tested", finding.get("title", "")))]
    if finding.get("what_happened"):
        tested.append(f"What happened: {finding['what_happened']}")
    if finding.get("expected"):
        tested.append(f"Expected: {finding['expected']}")
    lines.extend(["", "### What was tested", *tested, "", "### Input context"])

    has_input = False
    for j in matches:
        selected_steps = _finding_steps(finding, j)
        if not selected_steps:
            continue
        lines.append(f"Tier {j.get('tier', '-')} · coordinator {j.get('coordinator', '-')}")
        has_input = True
        for step in selected_steps:
            lines.append(f"**{step.get('step_id', '?')}** · {step.get('status', '?')}")
            lines.extend(_step_input_lines(step, j, include_heading=False))
    if not has_input:
        ctx_parts = []
        for key in ("goal", "host", "tier", "coordinator", "step_id"):
            if finding.get(key):
                ctx_parts.append(f"{key}={finding[key]}")
        lines.append(" · ".join(ctx_parts) if ctx_parts else "Not recorded.")

    lines.extend(["", "### Repro", str(finding.get("repro", "Not provided.")), "", "### Output evidence"])
    if evidence:
        lines.extend(["```text", str(evidence), "```"])
    for j in matches:
        for step in _finding_steps(finding, j):
            lines.append(f"**{step.get('step_id', '?')}** · {step.get('status', '?')}")
            lines.extend(_step_output_lines(step, include_heading=False))
    if finding.get("links"):
        lines.extend(finding["links"])
    elif finding.get("evidence_refs"):
        for ref in finding["evidence_refs"]:
            lines.append(f"- `{ref}`")
    if not evidence and not matches and not finding.get("links") and not finding.get("evidence_refs"):
        lines.extend(["```text", "(no additional lines)", "```"])

    lines.extend(["", "### Root cause", str(finding.get("root_cause", "TBD (triage pending)")),
                  "", "### Proposed fix", str(finding.get("proposed_fix", "TBD (triage pending)")),
                  "", "### Verify", str(finding.get("verify", "Rerun failed journey via scripts/run-round --rerun-failed")),
                  "", f"<!-- multidevice-test-fingerprint: {fp} -->"])
    return _body(lines, canaries), fp


def labels_for_finding(finding: dict[str, Any], *, partial: bool = False) -> list[str]:
    """Compute required GitHub labels for a bug/ux finding."""
    kind = str(finding.get("kind", "bug")).lower()
    kind_label = "ux" if kind == "ux" else "docs" if kind == "docs" else "bug"
    labels = ["multidevice-test", kind_label]
    case_id = str(finding.get("case", "")).strip().lower()
    if case_id:
        labels.append(case_id)
    if finding.get("needs_decision"):
        labels.append("needs-decision")
    if partial:
        labels.append("partial")
    # Deduplicate preserving order
    seen: set[str] = set()
    return [lbl for lbl in labels if not (lbl in seen or seen.add(lbl))]


def build_pr_summary_comment(
    round_data: dict[str, Any],
    round_issue_ref: str,
    finding_actions: list[dict[str, Any]],
    canaries: list[str],
) -> str:
    """Build the single PR summary comment for a test round."""
    round_title = build_round_title(round_data)
    overall = round_data.get("overall_result", "unknown")
    lines = [
        f"## {round_title}",
        "",
        f"- **Round issue**: {round_issue_ref}",
        f"- **Tier**: `{round_data.get('tier', 'both')}` | **Coordinator**: `{round_data.get('coordinator', 'unassigned')}`",
        f"- **Overall result**: `{overall}`",
    ]
    if round_data.get("partial"):
        lines.append("- **Note**: Partial round (`--partial`).")

    failed = [j["id"] for j in round_data.get("journeys", []) if j.get("status") in ("fail", "failed")]
    failed.extend(
        f"explorer:{g['goal']}" for g in _normalize_explorer_goals(round_data)
        if g.get("status") in ("fail", "failed")
    )
    lines.append("- **Failed**: " + (", ".join(failed) or "none"))
    if finding_actions:
        lines.extend(["", "### Issues filed / updated"])
        for action in finding_actions:
            kind = action.get("action")
            title = action.get("title", "")
            ref = action.get("issue_ref", "(pending)")
            if kind == "comment_existing":
                lines.append(f"- Still reproduces: {ref} — {title}")
            else:
                lines.append(f"- New ({action.get('kind', 'bug')}): {ref} — {title}")
    else:
        lines.extend(["", "No new bugs or UX issues filed in this round."])

    fix_prs = round_data.get("fix_prs", [])
    if fix_prs:
        lines.extend(["", "### Fix PRs"])
        for pr in fix_prs:
            lines.append(f"- {pr}")

    return _body(lines, canaries)


def _is_infra(result: dict[str, Any]) -> bool:
    return result.get("failure_class") == FAILURE_INFRA or result.get("status") == "infra_error"


def build_report_plan(
    round_data: dict[str, Any],
    *,
    repo: str,
    existing_open_issues: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """Build the complete GitHub API action plan (pure, deterministic, redacted).

    `existing_open_issues` is a list of `{number, id, title, body}` dicts used
    to detect an existing parent issue and deduplicate findings by fingerprint.
    """
    existing = existing_open_issues or []
    canaries = [str(c) for c in round_data.get("canaries", []) if c]
    partial = bool(round_data.get("partial", False))

    parent_existing = next(
        (iss for iss in existing if iss.get("title") == PARENT_ISSUE_TITLE),
        None,
    )
    existing_by_fp: dict[str, dict[str, Any]] = {}
    for iss in existing:
        fp = extract_fingerprint(iss.get("body", ""))
        if fp:
            existing_by_fp[fp] = iss

    required_labels: set[str] = {"multidevice-test"}
    if partial:
        required_labels.add("partial")

    round_title = redact_text(build_round_title(round_data), canaries)
    round_labels = ["multidevice-test"] + (["partial"] if partial else [])

    finding_plans: list[dict[str, Any]] = []
    for finding in round_data.get("findings", []):
        matches = [j for j in round_data.get("journeys", [])
                   if j.get("id") == finding.get("journey_id")
                   and (not finding.get("tier") or j.get("tier") == finding["tier"])]
        if finding.get("failure_class") != FAILURE_PRODUCT:
            if _is_infra(finding) or (any(map(_is_infra, matches)) and not any(
                j.get("status") in ("fail", "failed") and not _is_infra(j) for j in matches
            )):
                continue
        body, fp = build_finding_body(finding, canaries, matches)
        labels = labels_for_finding(finding, partial=partial)
        required_labels.update(labels)
        title = redact_text(
            f"[{finding.get('case', 'CASE')}] {finding.get('title', 'Untitled finding')}",
            canaries,
        )

        if fp in existing_by_fp:
            matched = existing_by_fp[fp]
            comment_body, _ = build_finding_body(finding, canaries, matches, f"Still reproduces in {round_title}.\n")
            finding_plans.append(
                {
                    "action": "comment_existing",
                    "kind": finding.get("kind", "bug"),
                    "fingerprint": fp,
                    "title": title,
                    "existing_issue_number": matched["number"],
                    "issue_ref": f"#{matched['number']}",
                    "endpoint": f"POST /repos/{repo}/issues/{matched['number']}/comments",
                    "payload": {"body": comment_body},
                }
            )
        else:
            finding_plans.append(
                {
                    "action": "create_sub_issue",
                    "kind": finding.get("kind", "bug"),
                    "fingerprint": fp,
                    "title": title,
                    "issue_ref": "<new-sub-issue>",
                    "create_endpoint": f"POST /repos/{repo}/issues",
                    "create_payload": {
                        "title": title,
                        "body": body,
                        "labels": labels,
                    },
                    "link_endpoint": f"POST /repos/{repo}/issues/<round_issue_number>/sub_issues",
                    "link_payload": {"sub_issue_id": "<child_numeric_issue_id>"},
                }
            )

        finding_plans[-1].update(
            journey_id=finding.get("journey_id"),
            goal=finding.get("goal"),
            tier=finding.get("tier"),
        )

    label_plans = [
        {
            "name": name,
            "color": DEFAULT_LABEL_COLORS.get(name, "c5def5"),
            "endpoint": f"POST /repos/{repo}/labels",
        }
        for name in sorted(required_labels)
    ]

    parent_plan: dict[str, Any]
    if parent_existing:
        parent_plan = {
            "action": "reuse_existing",
            "issue_number": parent_existing["number"],
            "issue_id": parent_existing.get("id"),
            "title": PARENT_ISSUE_TITLE,
        }
    else:
        parent_plan = {
            "action": "create",
            "endpoint": f"POST /repos/{repo}/issues",
            "payload": {
                "title": PARENT_ISSUE_TITLE,
                "body": "Tracking parent issue for automated manual-style multi-device test rounds.",
                "labels": ["multidevice-test"],
            },
        }

    round_plan = {
        "create_endpoint": f"POST /repos/{repo}/issues",
        "create_payload": {
            "title": round_title,
            "body": build_round_body(round_data, canaries, finding_plans),
            "labels": round_labels,
        },
        "link_to_parent_endpoint": f"POST /repos/{repo}/issues/<parent_issue_number>/sub_issues",
        "link_to_parent_payload": {"sub_issue_id": "<round_numeric_issue_id>"},
    }

    pr_comment_plan: dict[str, Any] | None = None
    if round_data.get("pr_number"):
        pr_num = int(round_data["pr_number"])
        pr_comment_plan = {
            "pr_number": pr_num,
            "endpoint": f"POST /repos/{repo}/issues/{pr_num}/comments",
            "payload": {
                "body": build_pr_summary_comment(
                    round_data, "<round_issue_ref>", finding_plans, canaries
                )
            },
        }

    return redact_structure(
        {
            "repo": repo,
            "labels": label_plans,
            "parent_issue": parent_plan,
            "round_issue": round_plan,
            "findings": finding_plans,
            "pr_comment": pr_comment_plan,
        },
        canaries,
    )


def _gh_api(
    endpoint: str,
    *,
    method: str = "GET",
    payload: dict[str, Any] | None = None,
) -> Any:
    """Invoke `gh api` with JSON stdin payload and return parsed JSON."""
    cmd = [
        "gh",
        "api",
        endpoint,
        "-X",
        method,
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        "X-GitHub-Api-Version: 2022-11-28",
    ]
    stdin_data = None
    if payload is not None:
        cmd.extend(["--input", "-"])
        stdin_data = json.dumps(payload)

    proc = subprocess.run(
        cmd,
        input=stdin_data,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"gh api {method} {endpoint} failed (exit {proc.returncode}): {proc.stderr.strip()}"
        )
    return json.loads(proc.stdout) if proc.stdout.strip() else {}


def list_open_issues(repo: str) -> list[dict[str, Any]]:
    """List open issues with label `multidevice-test` plus the parent issue."""
    issues = _gh_api(f"repos/{repo}/issues?state=open&per_page=100")
    return [
        {
            "number": iss["number"],
            "id": iss["id"],
            "title": iss.get("title", ""),
            "body": iss.get("body", "") or "",
        }
        for iss in issues
        if isinstance(iss, dict) and "pull_request" not in iss
    ]


def execute_report_plan(
    round_data: dict[str, Any],
    *,
    repo: str,
) -> dict[str, Any]:
    """Execute the GitHub report plan against the live repository via `gh api`."""
    existing = list_open_issues(repo)
    plan = build_report_plan(round_data, repo=repo, existing_open_issues=existing)
    canaries = [str(c) for c in round_data.get("canaries", []) if c]

    # 1. Ensure labels exist
    existing_labels = {
        lbl.get("name")
        for lbl in _gh_api(f"repos/{repo}/labels?per_page=100")
        if isinstance(lbl, dict)
    }
    for lbl in plan["labels"]:
        if lbl["name"] not in existing_labels:
            _gh_api(
                f"repos/{repo}/labels",
                method="POST",
                payload={"name": lbl["name"], "color": lbl["color"]},
            )

    # 2. Ensure parent issue
    parent_plan = plan["parent_issue"]
    if parent_plan["action"] == "reuse_existing":
        parent_number = parent_plan["issue_number"]
    else:
        created_parent = _gh_api(
            f"repos/{repo}/issues", method="POST", payload=parent_plan["payload"]
        )
        parent_number = created_parent["number"]

    # 3. Create round sub-issue and attach to parent using numeric `id`
    created_round = _gh_api(
        f"repos/{repo}/issues",
        method="POST",
        payload=plan["round_issue"]["create_payload"],
    )
    round_number = created_round["number"]
    round_db_id = int(created_round["id"])
    _gh_api(
        f"repos/{repo}/issues/{parent_number}/sub_issues",
        method="POST",
        payload={"sub_issue_id": round_db_id},
    )

    # 4. File or dedupe findings
    executed_findings: list[dict[str, Any]] = []
    for fplan in plan["findings"]:
        if fplan["action"] == "comment_existing":
            num = fplan["existing_issue_number"]
            _gh_api(
                f"repos/{repo}/issues/{num}/comments",
                method="POST",
                payload=fplan["payload"],
            )
            executed_findings.append(
                {
                    "action": "comment_existing",
                    "kind": fplan["kind"],
                    "title": fplan["title"],
                    "issue_ref": f"#{num}",
                }
            )
        else:
            created_child = _gh_api(
                f"repos/{repo}/issues",
                method="POST",
                payload=fplan["create_payload"],
            )
            child_num = created_child["number"]
            child_db_id = int(created_child["id"])
            _gh_api(
                f"repos/{repo}/issues/{round_number}/sub_issues",
                method="POST",
                payload={"sub_issue_id": child_db_id},
            )
            executed_findings.append(
                {
                    "action": "create_sub_issue",
                    "kind": fplan["kind"],
                    "title": fplan["title"],
                    "issue_ref": f"#{child_num}",
                }
            )

    if executed_findings:
        for action, executed in zip(plan["findings"], executed_findings):
            action["issue_ref"] = executed["issue_ref"]
        linked = build_round_body(round_data, canaries, plan["findings"])
        if linked != plan["round_issue"]["create_payload"]["body"]:
            _gh_api(f"repos/{repo}/issues/{round_number}", method="PATCH", payload={"body": linked})

    # 5. One PR summary comment
    pr_comment_url = None
    if round_data.get("pr_number"):
        pr_num = int(round_data["pr_number"])
        comment_body = build_pr_summary_comment(
            round_data, f"#{round_number}", executed_findings, canaries
        )
        comment_res = _gh_api(
            f"repos/{repo}/issues/{pr_num}/comments",
            method="POST",
            payload={"body": comment_body},
        )
        pr_comment_url = comment_res.get("html_url")

    return {
        "repo": repo,
        "parent_issue_number": parent_number,
        "round_issue_number": round_number,
        "findings": executed_findings,
        "pr_comment_url": pr_comment_url,
    }
