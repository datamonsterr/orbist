"""GitHub reporting, sub-issue linking, fingerprint dedupe, and secret redaction."""

from __future__ import annotations

from difflib import SequenceMatcher
import hashlib
import html
import shlex
import json
from pathlib import Path
import re
import subprocess
from typing import Any

from .budgets import FAILURE_INFRA, FAILURE_PRODUCT, normalize_reason
from .explore_merge import normalize_title
from .redaction import redact_structure, redact_text

PARENT_ISSUE_TITLE = "Manual multi-device test"
FINGERPRINT_COMMENT_RE = re.compile(
    r"<!--\s*multidevice-test-fingerprint:\s*(.+?)\s*-->"
)
ROUND_ID_RE = re.compile(r"^(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(?:\d{2})?Z$")
FIXES_ISSUE_RE = re.compile(r"\b(?:fixes|closes|resolves)\s+#(\d+)\b", re.I)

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
    return match.group(1).strip() if match else None


def pr_comment_marker(round_data: dict[str, Any]) -> str:
    """Stable HTML comment marker used to avoid duplicate PR summary comments."""
    ident = str(round_data.get("round_id") or round_data.get("date") or "unknown").strip()
    return f"<!-- multidevice-test-round: {ident} -->"


def build_round_title(round_data: dict[str, Any]) -> str:
    """Build a unique round sub-issue title: `Round YYYY-MM-DD HH:MMZ @ <sha> (<target>) [partial]`."""
    round_id = str(round_data.get("round_id") or "")
    match = ROUND_ID_RE.match(round_id)
    if match:
        stamp = f"{match.group(1)}-{match.group(2)}-{match.group(3)} {match.group(4)}:{match.group(5)}Z"
    else:
        stamp = str(round_data.get("date", "unknown-date"))
    sha = str(round_data.get("sha", "unknown"))[:7]
    pr_number = round_data.get("pr_number")
    branch = round_data.get("branch", "unknown")
    target = f"PR #{pr_number}" if pr_number else str(branch)
    partial_tag = " [partial]" if round_data.get("partial") else ""
    return f"Round {stamp} @ {sha} ({target}){partial_tag}"


BODY_LIMIT = 65_536
SECTIONS = ("Failed", "Blocked / infra (harness)", "Passed", "Not implemented / stale")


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
    for key in ("explorer_runs", "explorer", "explore"):
        raw = round_data.get(key)
        if raw is None:
            continue
        goals = []
        if isinstance(raw, dict):
            for goal_id, item in raw.items():
                if isinstance(item, dict):
                    goals.append(dict(item, goal=str(item.get("goal") or item.get("id") or goal_id)))
            return goals
        if isinstance(raw, list):
            for idx, item in enumerate(raw):
                if isinstance(item, dict):
                    goals.append(dict(item, goal=str(item.get("goal") or item.get("id") or f"goal-{idx + 1}")))
            return goals
    return []


def _strip_case_prefix(title: str) -> str:
    return re.sub(r"^\[[^\]]+\]\s*", "", title or "").strip().lower()


def _match_friction_ref(goal_id: str, friction_item: dict[str, Any], actions: Any) -> str | None:
    target = str(friction_item.get("title", "")).strip().lower()
    if not target:
        return None
    for action in actions:
        a_goal = action.get("goal")
        a_jid = action.get("journey_id")
        if (goal_id not in action.get("goals", []) and a_goal != goal_id
                and a_jid not in (goal_id, f"EXPLORE-{goal_id}")):
            continue
        raw_title = str(action.get("raw_title") or _strip_case_prefix(str(action.get("title", "")))).strip().lower()
        if normalize_title(raw_title) == normalize_title(target) or (
            friction_item.get("duplicate_of") and action.get("issue_ref") == f"#{friction_item['duplicate_of']}"
        ):
            ref = action.get("issue_ref")
            if ref:
                return str(ref)
    return None


def _explorer_lines(goal, actions=()):
    hosts = goal.get("hosts")
    host_str = ", ".join(hosts) if isinstance(hosts, list) and hosts else str(hosts or "unspecified")
    persona = str(goal.get("persona") or "First-time user (public docs + CLI --help only)")
    context = [f"mode=explorer", f"goal={goal['goal']}", f"persona={persona}", f"hosts={host_str}"]
    if goal.get("tier"):
        context.append(f"tier={goal['tier']}")
    lines = [
        "",
        "**Input context**",
        " · ".join(context),
    ]
    if goal.get("brief_excerpt"):
        lines.append(f"> {goal['brief_excerpt']}")

    lines.append(
        f"**Output evidence** · status {goal.get('status', 'unknown')} · "
        f"{goal.get('steps_taken', '?')} steps · {goal.get('time_to_goal_s', '?')}s"
    )

    transcript_steps = goal.get("transcript_steps") or []
    if transcript_steps:
        lines.append("")
        lines.append("**Transcript steps**")
        for idx, step in enumerate(transcript_steps, 1):
            host = step.get("host", "?")
            rc = step.get("exit_code")
            rc_str = f"exit {rc}" if rc is not None else step.get("kind", "step")
            dur = step.get("duration_s")
            dur_str = f" · {dur}s" if dur is not None else ""
            cmd = str(step.get("cmd", "")).replace("`", "'")
            if len(cmd) > 160:
                cmd = cmd[:160] + "…"
            lines.append(f"{idx}. `{host}` · {rc_str}{dur_str} — `{cmd}`")
            excerpt = step.get("stderr_excerpt") or step.get("stdout_excerpt") or ""
            if excerpt:
                first_line = " / ".join(
                    ln.strip() for ln in excerpt.splitlines() if ln.strip()
                )[:200]
                if first_line:
                    lines.append(f"   > {first_line}")

    if goal.get("links"):
        lines.append("")
        lines.extend(goal["links"])
    elif goal.get("transcript"):
        lines.append(f"Transcript: `{goal['transcript']}`")

    friction = goal.get("friction", [])
    if friction:
        lines.append("")
        lines.append("**Friction**")
        for item in friction:
            if not isinstance(item, dict):
                continue
            sev = item.get("severity", "info")
            kind = item.get("kind", "ux")
            title = item.get("title", "Untitled friction")
            detail = item.get("what_happened", "")
            expected = item.get("expected", "")
            ref = _match_friction_ref(goal["goal"], item, actions)
            ref_tag = f" ({ref})" if ref else ""
            line = f"- [{kind}/{sev}] {title}{ref_tag}"
            if detail:
                line += f": {detail}"
            if expected:
                line += f" (expected: {expected})"
            lines.append(line)
    return lines


def _journey_failing_fingerprints(journey: dict[str, Any]) -> list[str]:
    fps: list[str] = []
    if journey.get("fingerprint"):
        fps.append(str(journey["fingerprint"]).strip())
    jid = str(journey.get("id", "")).strip()
    for step in journey.get("steps", []):
        if step.get("status") not in ("pass", "passed"):
            reason = normalize_reason(str(step.get("reason", "")))
            fps.append(f"{jid}|{step.get('step_id', '')}|{reason}")
    return fps


def _index_triage_findings(round_data: dict[str, Any]) -> dict[str, dict[str, Any]]:
    by_fp: dict[str, dict[str, Any]] = {}
    for finding in round_data.get("findings", []):
        fp = finding.get("fingerprint")
        if not fp:
            continue
        key = str(fp).strip().lower()
        # Prefer infra or explicit triage findings if multiple share a fingerprint.
        if key not in by_fp or finding.get("failure_class") == FAILURE_INFRA:
            by_fp[key] = finding
    return by_fp


def _match_triage_finding(
    journey: dict[str, Any], triage_by_fp: dict[str, dict[str, Any]]
) -> dict[str, Any] | None:
    for fp in _journey_failing_fingerprints(journey):
        hit = triage_by_fp.get(fp.lower())
        if hit is not None:
            return hit
    return None


def _triage_summary_lines(triage: dict[str, Any]) -> list[str]:
    lines = [
        f"**Triage verdict**: `{triage.get('failure_class', 'infra')}` — {triage.get('title', '')}"
    ]
    if triage.get("root_cause"):
        lines.append(f"- **Root cause**: {triage['root_cause']}")
    jfix = triage.get("journey_fix")
    if isinstance(jfix, dict):
        file_ref = f" (`{jfix['file']}`)" if jfix.get("file") else ""
        issues = jfix.get("issues") or []
        steps = jfix.get("corrected_steps") or []
        summary_parts = []
        if issues:
            summary_parts.append("; ".join(str(x) for x in issues[:3]))
        if steps:
            summary_parts.append(f"{len(steps)} corrected steps in triage")
        detail = " — ".join(summary_parts) if summary_parts else str(triage.get("proposed_fix", ""))
        lines.append(f"- **Journey fix**{file_ref}: {detail}")
    elif jfix:
        lines.append(f"- **Journey fix**: {jfix}")
    elif triage.get("proposed_fix"):
        lines.append(f"- **Journey fix**: {triage['proposed_fix']}")
    return lines


def _section(journey, refs, triage_finding=None):
    status = journey.get("status")
    if status in ("not-implemented", "stale"):
        return SECTIONS[3]
    if status in ("pass", "passed"):
        return SECTIONS[2]
    if triage_finding is not None:
        if triage_finding.get("failure_class") == FAILURE_INFRA:
            return SECTIONS[1]
        if triage_finding.get("failure_class") == FAILURE_PRODUCT:
            return SECTIONS[0]
    if refs or (status in ("fail", "failed") and not _is_infra(journey)):
        return SECTIONS[0]
    return SECTIONS[1]


def _rotation_label(journey: dict[str, Any], section: str) -> str:
    coord = str(journey.get("coordinator") or "-")
    if section == SECTIONS[1]:
        return f"{coord}: infra"
    if section == SECTIONS[2]:
        return f"{coord}: pass"
    if section == SECTIONS[3]:
        return f"{coord}: {journey.get('status', 'stale')}"
    return f"{coord}: {journey.get('status', 'fail')}"


def _classify_journey_groups(round_data, actions=()):
    """Group journey rotations by (id, tier) and classify each rotation with triage."""
    triage_by_fp = _index_triage_findings(round_data)
    groups: dict[tuple[str, str], list[dict[str, Any]]] = {}
    for j in round_data.get("journeys", []):
        key = (str(j["id"]), str(j.get("tier", "-")))
        groups.setdefault(key, []).append(j)

    classified = []
    section_rank = {SECTIONS[0]: 0, SECTIONS[1]: 1, SECTIONS[2]: 2, SECTIONS[3]: 3}
    for (jid, tier), rotations in groups.items():
        refs = list(
            dict.fromkeys(
                a["issue_ref"]
                for a in actions
                if a.get("journey_id") == jid
                and (not a.get("tier") or a["tier"] == tier)
                and a.get("issue_ref")
            )
        )
        rot_entries = []
        for j in rotations:
            triage = _match_triage_finding(j, triage_by_fp)
            sec = _section(j, refs, triage)
            fps = _journey_failing_fingerprints(j)
            rot_entries.append(
                {
                    "journey": j,
                    "section": sec,
                    "triage": triage,
                    "fp": fps[0] if fps else "",
                }
            )
        group_section = min((r["section"] for r in rot_entries), key=lambda s: section_rank[s])
        classified.append(
            {
                "id": jid,
                "tier": tier,
                "section": group_section,
                "refs": refs,
                "rotations": rot_entries,
            }
        )
    return classified


def format_coordinator(round_data: dict[str, Any]) -> str:
    """Render coordinator summary, recording per-rotation coordinators for container runs."""
    tier = str(round_data.get("tier") or "").strip().lower()

    def _ordered_unique(values: list[str]) -> list[str]:
        seen: list[str] = []
        for val in values:
            item = str(val or "").strip()
            if item and item not in seen:
                seen.append(item)
        return seen

    container_coords = _ordered_unique(
        [
            str(j.get("coordinator", ""))
            for j in round_data.get("journeys", [])
            if str(j.get("tier", "")).lower() == "containers"
        ]
    )
    if not container_coords and tier in ("containers", "both"):
        raw = round_data.get("coordinators") or round_data.get("container_rotations") or []
        if isinstance(raw, list):
            container_coords = _ordered_unique([str(c) for c in raw])

    real_coords = _ordered_unique(
        [
            str(j.get("coordinator", ""))
            for j in round_data.get("journeys", [])
            if str(j.get("tier", "")).lower() == "real"
        ]
    )
    if not real_coords:
        real_rot = round_data.get("real_rotation")
        if isinstance(real_rot, dict) and real_rot.get("coordinator"):
            real_coords = [str(real_rot["coordinator"]).strip()]

    if tier == "containers":
        if container_coords:
            return "/".join(container_coords)
        return str(round_data.get("coordinator") or "unassigned")

    if tier == "both":
        parts: list[str] = []
        if container_coords:
            parts.append(f"{'/'.join(container_coords)} (containers)")
        real_label = "/".join(real_coords) or str(round_data.get("coordinator") or "").strip()
        if real_label and real_label not in ("unassigned", "/".join(container_coords)):
            if parts and "(containers)" not in real_label:
                parts.append(f"{real_label} (real)")
            elif not parts:
                parts.append(real_label)
        return ", ".join(parts) if parts else "unassigned"

    if real_coords:
        return "/".join(real_coords)
    return str(round_data.get("coordinator") or "unassigned")


def build_round_body(round_data, canaries, actions=()):
    sections = {key: [] for key in SECTIONS}
    passed_steps = []

    explorer_counts = {key: 0 for key in SECTIONS[:3]}
    for goal in _normalize_explorer_goals(round_data):
        refs = list(
            dict.fromkeys(
                a["issue_ref"]
                for a in actions
                if (
                    a.get("goal") == goal["goal"]
                    or goal["goal"] in a.get("goals", [])
                    or a.get("journey_id") in (goal["goal"], f"EXPLORE-{goal['goal']}")
                )
                and a.get("issue_ref")
            )
        )
        status = str(goal.get("status", "blocked")).lower()
        if status in ("pass", "passed"):
            section = SECTIONS[2]
        else:
            # Failed and blocked explorer goals go in Failed (first).
            section = SECTIONS[0]
        explorer_counts[section] += 1
        sections[section].append(("explorer", goal, [], refs))

    for group in _classify_journey_groups(round_data, actions):
        section = group["section"]
        if section != SECTIONS[2]:
            # Collect passed steps once per journey group (collapse identical repeats across rotations).
            first_with_passed = None
            passed_coords = []
            for rot in group["rotations"]:
                j = rot["journey"]
                psteps = [s for s in j.get("steps", []) if s.get("status") == "pass"]
                if psteps:
                    if first_with_passed is None:
                        first_with_passed = (j, psteps)
                    passed_coords.append(str(j.get("coordinator", "-")))
            if first_with_passed is not None:
                passed_steps.append(("passed_steps_group", group, first_with_passed, passed_coords))
        sections[section].append(("journey_group", group, [], group["refs"]))

    pr_num = round_data.get("pr_number")
    branch = round_data.get("branch")
    target = f"PR #{pr_num}" + (f" (`{branch}`)" if branch else "") if pr_num else f"`{branch or 'PR head'}`"
    lines = [
        f"## {build_round_title(round_data)}",
        "",
        f"- **Target**: {target} @ `{round_data.get('sha')}`",
        f"- **Tier**: {round_data.get('tier')} · **Coordinator**: {format_coordinator(round_data)}",
        f"- **Partial**: {'yes' if round_data.get('partial') else 'no'} · **Overall result**: {round_data.get('overall_result')}",
        "- **Journeys**: " + " · ".join(
            f"{key} {sum(1 for kind, *_ in items if kind == 'journey_group')}"
            for key, items in sections.items()
        ),
    ]
    if any(explorer_counts.values()):
        lines.append(
            "- **Explorer**: "
            + " · ".join(f"{key} {count}" for key, count in explorer_counts.items())
        )
    refs = dict.fromkeys(a["issue_ref"] for a in actions if (a.get("issue_ref") or "").startswith("#"))
    if refs:
        lines.append("- **Issues**: " + ", ".join(refs))
    if round_data.get("budget_stop_reason"):
        lines.append(f"- **Budget stop**: {round_data['budget_stop_reason']}")

    for key, items in sections.items():
        lines.extend(["", "### " + key])
        render_items = list(items) + (passed_steps if key == SECTIONS[2] else [])
        if not render_items:
            lines.append("None")
        for kind, entry, _steps, refs in render_items:
            if kind == "explorer":
                title = (
                    f"Explorer: {entry['goal']} · {entry.get('status', 'unknown')} · "
                    f"{entry.get('steps_taken', '?')} steps · {entry.get('time_to_goal_s', '?')}s"
                )
                if key == SECTIONS[2]:
                    lines.extend(["", f"<details><summary>{html.escape(title)}</summary>", ""])
                else:
                    lines.extend(["", "#### " + title])
                if refs:
                    lines.append("Issues " + ", ".join(refs))
                lines.extend(_explorer_lines(entry, actions))
                if key == SECTIONS[2]:
                    lines.extend(["", "</details>"])
                continue

            if kind == "passed_steps_group":
                group = entry
                j, psteps = _steps
                coords = refs  # passed_coords stored in 4th slot
                coord_str = ", ".join(coords)
                title = (
                    f"{j['id']} {j.get('title', '')} · {', '.join(j.get('spec_cases', []))} · "
                    f"{group['tier']} (passed steps only · {coord_str})"
                )
                lines.extend(["", f"<details><summary>{html.escape(title)}</summary>", ""])
                if len(coords) > 1:
                    lines.append(f"_Identical passed steps across {coord_str}; showing {coords[0]}._")
                for step in psteps:
                    lines.extend(_step_lines(step, j))
                lines.extend(["", "</details>"])
                continue

            group = entry
            rotations = group["rotations"]
            first_j = rotations[0]["journey"]
            title = (
                f"{first_j['id']} {first_j.get('title', '')} · "
                f"{', '.join(first_j.get('spec_cases', []))} · {group['tier']}"
            )
            rot_status_line = "**Rotations**: " + " · ".join(
                _rotation_label(r["journey"], r["section"]) for r in rotations
            )

            if key == SECTIONS[2]:
                coords = [str(r["journey"].get("coordinator", "-")) for r in rotations]
                summary_title = f"{title} ({', '.join(coords)})"
                lines.extend(["", f"<details><summary>{html.escape(summary_title)}</summary>", ""])
                lines.append(rot_status_line)
                if refs:
                    lines.append("Issues " + ", ".join(refs))
                if not first_j.get("steps"):
                    lines.append(first_j.get("summary", ""))
                for step in first_j.get("steps", []):
                    lines.extend(_step_lines(step, first_j))
                lines.extend(["", "</details>"])
                continue

            lines.extend(["", "#### " + title])
            lines.append(rot_status_line)
            if refs:
                lines.append("Issues " + ", ".join(refs))

            # Pick failing/non-passing rotations, preferring ones matching the group's section.
            non_pass = [r for r in rotations if r["section"] != SECTIONS[2]] or rotations
            primary = next((r for r in non_pass if r["section"] == key), non_pass[0])

            # Group identical failing fingerprints across rotations.
            by_fp: dict[str, list[dict[str, Any]]] = {}
            for r in non_pass:
                by_fp.setdefault(r["fp"], []).append(r)

            if primary["triage"] and primary["triage"].get("failure_class") == FAILURE_INFRA:
                lines.extend(_triage_summary_lines(primary["triage"]))

            for fp_idx, (_fp, fp_rots) in enumerate(by_fp.items()):
                rep = fp_rots[0]
                rep_j = rep["journey"]
                rep_coords = [str(r["journey"].get("coordinator", "-")) for r in fp_rots]
                if len(fp_rots) > 1:
                    lines.append(
                        f"_Identical failure across {', '.join(rep_coords)}; showing {rep_coords[0]}._"
                    )
                elif fp_idx > 0:
                    lines.append(f"_Distinct failure on {rep_coords[0]}:_")
                if rep_j.get("summary"):
                    lines.append(rep_j["summary"])
                failing_steps = [s for s in rep_j.get("steps", []) if s.get("status") != "pass"]
                for step in failing_steps:
                    lines.extend(_step_lines(step, rep_j))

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
    if failed:
        return failed
    png_steps = [
        s
        for s in steps
        if any(str(a).lower().endswith(".png") for a in s.get("artifacts", []))
        or any("?raw=true" in str(lnk) for lnk in s.get("links", []))
    ]
    return png_steps if png_steps else steps[-1:]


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
    *,
    fix_prs: list[str] | None = None,
) -> str:
    """Build the single PR summary comment for a test round (failed first)."""
    round_title = build_round_title(round_data)
    overall = round_data.get("overall_result", "unknown")

    groups = _classify_journey_groups(round_data, finding_actions)
    failed_items = [g["id"] for g in groups if g["section"] == SECTIONS[0]]
    infra_items = [g["id"] for g in groups if g["section"] == SECTIONS[1]]
    passed_items = [g["id"] for g in groups if g["section"] == SECTIONS[2]]

    for goal in _normalize_explorer_goals(round_data):
        status = str(goal.get("status", "blocked")).lower()
        if status in ("pass", "passed"):
            passed_items.append(f"explorer:{goal['goal']}")
        else:
            failed_items.append(f"explorer:{goal['goal']}")

    lines = [
        f"## {round_title}",
        "",
        f"- **Failed**: {', '.join(failed_items) or 'none'}",
        f"- **Blocked / infra (harness)**: {', '.join(infra_items) or 'none'}",
        f"- **Passed**: {', '.join(passed_items) or 'none'}",
        f"- **Round issue**: {round_issue_ref}",
        f"- **Tier**: `{round_data.get('tier', 'both')}` | **Coordinator**: `{format_coordinator(round_data)}` | **Overall**: `{overall}`",
    ]
    if round_data.get("partial"):
        lines.append("- **Note**: Partial round (`--partial`).")

    if finding_actions:
        lines.extend(["", "### Sub-issues"])
        for action in finding_actions:
            kind = action.get("action")
            title = action.get("title", "")
            ref = action.get("issue_ref", "(pending)")
            if kind == "comment_existing":
                lines.append(f"- Still reproduces: {ref} — {title}")
            elif kind == "existing_sub_issue":
                lines.append(f"- {ref} — {title}")
            else:
                lines.append(f"- New ({action.get('kind', 'bug')}): {ref} — {title}")
    else:
        lines.extend(["", "No new bugs or UX issues filed in this round."])

    merged_fix_prs = list(dict.fromkeys([*(fix_prs or []), *round_data.get("fix_prs", [])]))
    if merged_fix_prs:
        lines.extend(["", "### Fix PRs"])
        for pr in merged_fix_prs:
            lines.append(f"- {pr}")

    lines.extend(["", pr_comment_marker(round_data)])
    return _body(lines, canaries)


def _is_infra(result: dict[str, Any]) -> bool:
    return result.get("failure_class") == FAILURE_INFRA or result.get("status") == "infra_error"


def is_finding_issue(issue):
    title = issue.get("title", "")
    return title != PARENT_ISSUE_TITLE and not title.startswith("Round ")


def _match_issue(finding, title, issues):
    number = finding.get("duplicate_of")
    if number is not None:
        if type(number) is not int or number <= 0:
            raise ValueError("duplicate_of must be a positive issue number")
        return {"number": number}
    fp = compute_fingerprint(finding)
    target = normalize_title(title)
    best = None
    threshold = 0.85
    for issue in issues:
        if not is_finding_issue(issue):
            continue
        if extract_fingerprint(issue.get("body", "")) == fp:
            return issue
        candidate = normalize_title(issue.get("title", ""))
        if target and candidate:
            ratio = SequenceMatcher(None, target, candidate).ratio()
            if ratio >= threshold:
                best, threshold = issue, ratio
    return best


def build_report_plan(
    round_data: dict[str, Any],
    *,
    repo: str,
    existing_open_issues: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """Build the complete GitHub API action plan (pure, deterministic, redacted).

    `existing_open_issues` is a list of `{number, id, title, body}` dicts used
    to find the parent and match findings by issue number, fingerprint or title.
    """
    existing = existing_open_issues or []
    canaries = [str(c) for c in round_data.get("canaries", []) if c]
    partial = bool(round_data.get("partial", False))

    parent_existing = next(
        (iss for iss in existing if iss.get("title") == PARENT_ISSUE_TITLE),
        None,
    )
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

        matched = _match_issue(finding, title, existing)
        if matched:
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
            goals=finding.get("goals", []),
            tier=finding.get("tier"),
            raw_title=finding.get("title"),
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
    proc = subprocess.run(
        ["gh", "issue", "list", "--repo", repo, "--label", "multidevice-test",
         "--state", "open", "--json", "number,title,body,parent", "--limit", "1000"],
        capture_output=True, text=True, check=True,
    )
    issues = json.loads(proc.stdout)
    # Findings are children of round trackers, themselves children of the parent.
    parents = {i["number"]: i.get("parent") or {} for i in issues}
    for parent in list(parents.values()):
        if parent.get("title", "").startswith("Round ") and parent["number"] not in parents:
            # A closed round can still have open findings.
            result = subprocess.run(
                ["gh", "issue", "view", str(parent["number"]), "--repo", repo, "--json", "parent"],
                capture_output=True, text=True, check=True,
            )
            parents[parent["number"]] = json.loads(result.stdout).get("parent") or {}

    scoped = []
    for issue in issues:
        parent = parents[issue["number"]]
        grandparent = parents.get(parent.get("number"), {})
        if PARENT_ISSUE_TITLE in (issue["title"], parent.get("title"), grandparent.get("title")):
            scoped.append(issue)
    return scoped


def detect_open_pr(branch: str | None, repo: str | None = None) -> int | None:
    """Detect an open PR number for `branch` via `gh pr list --head <branch> --json number`."""
    if not branch:
        return None
    cmd = ["gh", "pr", "list", "--head", str(branch), "--state", "open", "--json", "number"]
    if repo:
        cmd.extend(["--repo", repo])
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    except OSError:
        return None
    if proc.returncode != 0 or not proc.stdout.strip():
        return None
    try:
        items = json.loads(proc.stdout)
    except json.JSONDecodeError:
        return None
    if isinstance(items, list) and items and isinstance(items[0], dict) and items[0].get("number"):
        return int(items[0]["number"])
    return None


def find_fix_prs(
    repo: str,
    issue_numbers: list[int],
    round_data: dict[str, Any] | None = None,
) -> list[str]:
    """Find open PRs referencing `Fixes #N` for sub-issues, plus any finding `related_pr`."""
    cmd = [
        "gh",
        "pr",
        "list",
        "--repo",
        repo,
        "--state",
        "open",
        "--json",
        "number,title,body",
        "--limit",
        "100",
    ]
    prs: list[dict[str, Any]] = []
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        if proc.returncode == 0 and proc.stdout.strip():
            parsed = json.loads(proc.stdout)
            if isinstance(parsed, list):
                prs = [p for p in parsed if isinstance(p, dict)]
    except (OSError, json.JSONDecodeError):
        prs = []

    pr_by_num = {int(p["number"]): p for p in prs if p.get("number")}
    wanted = {int(n) for n in issue_numbers}
    found: list[str] = []
    seen_prs: set[int] = set()

    for pr in prs:
        num = pr.get("number")
        if not num:
            continue
        body = str(pr.get("body") or "")
        matched = sorted({int(m.group(1)) for m in FIXES_ISSUE_RE.finditer(body) if int(m.group(1)) in wanted})
        if matched:
            refs = ", ".join(f"#{n}" for n in matched)
            found.append(f"#{num} — {pr.get('title', '')} (Fixes {refs})")
            seen_prs.add(int(num))

    if round_data:
        for finding in round_data.get("findings", []):
            rel = finding.get("related_pr")
            if not rel:
                continue
            m = re.search(r"#?(\d+)", str(rel))
            if not m:
                continue
            pr_num = int(m.group(1))
            if pr_num in seen_prs:
                continue
            seen_prs.add(pr_num)
            pr_info = pr_by_num.get(pr_num)
            if pr_info:
                found.append(f"#{pr_num} — {pr_info.get('title', '')}")
            else:
                found.append(f"#{pr_num}")

    return found


def _post_pr_comment_if_missing(
    repo: str,
    pr_num: int,
    comment_body: str,
    marker: str,
) -> tuple[str | None, bool]:
    """Post PR comment unless an existing comment already contains `marker`."""
    existing_comments = _gh_api(f"repos/{repo}/issues/{pr_num}/comments?per_page=100")
    if isinstance(existing_comments, list):
        for comment in existing_comments:
            if isinstance(comment, dict) and marker in (comment.get("body") or ""):
                return comment.get("html_url"), True
    created = _gh_api(
        f"repos/{repo}/issues/{pr_num}/comments",
        method="POST",
        payload={"body": comment_body},
    )
    return created.get("html_url"), False


def _list_sub_issues(repo: str, issue_number: int) -> list[dict[str, Any]]:
    items = _gh_api(f"repos/{repo}/issues/{issue_number}/sub_issues?per_page=100")
    if not isinstance(items, list):
        return []
    return [
        {
            "number": iss["number"],
            "id": iss.get("id"),
            "title": iss.get("title", ""),
            "body": iss.get("body", "") or "",
        }
        for iss in items
        if isinstance(iss, dict) and "number" in iss
    ]


def _match_existing_sub_issues(
    round_data: dict[str, Any],
    existing_issues: list[dict[str, Any]],
    canaries: list[str],
) -> list[dict[str, Any]]:
    """Map non-infra findings in `round_data` to existing GitHub sub-issues without creating any."""
    actions: list[dict[str, Any]] = []
    seen_nums: set[int] = set()
    for finding in round_data.get("findings", []):
        if finding.get("failure_class") == FAILURE_INFRA:
            continue
        fp = compute_fingerprint(finding)
        title = redact_text(
            f"[{finding.get('case', 'CASE')}] {finding.get('title', 'Untitled finding')}",
            canaries,
        )
        matched = _match_issue(finding, title, existing_issues)
        if not matched:
            continue
        num = int(matched["number"])
        if num in seen_nums:
            continue
        seen_nums.add(num)
        actions.append(
            {
                "action": "existing_sub_issue",
                "kind": finding.get("kind", "bug"),
                "fingerprint": fp,
                "title": matched.get("title", title),
                "raw_title": finding.get("title"),
                "issue_ref": f"#{num}",
                "issue_number": num,
                "journey_id": finding.get("journey_id"),
                "goal": finding.get("goal"),
                "goals": finding.get("goals", []),
                "tier": finding.get("tier"),
            }
        )
    # Also include any linked sub-issues that didn't match a finding entry directly.
    for iss in existing_issues:
        num = int(iss["number"])
        if num not in seen_nums and iss.get("from_sub_issues"):
            seen_nums.add(num)
            actions.append(
                {
                    "action": "existing_sub_issue",
                    "kind": "bug",
                    "title": iss.get("title", ""),
                    "raw_title": _strip_case_prefix(iss.get("title", "")),
                    "issue_ref": f"#{num}",
                    "issue_number": num,
                }
            )
    return actions


def update_round_issue(
    round_data: dict[str, Any],
    *,
    repo: str,
    round_issue_number: int,
) -> dict[str, Any]:
    """Re-render and PATCH an existing round issue body/title, and post the PR comment once."""
    work_data = dict(round_data)
    if not work_data.get("pr_number"):
        detected = detect_open_pr(work_data.get("branch"), repo=repo)
        if detected is not None:
            work_data["pr_number"] = detected

    canaries = [str(c) for c in work_data.get("canaries", []) if c]
    sub_issues = _list_sub_issues(repo, round_issue_number)
    for iss in sub_issues:
        iss["from_sub_issues"] = True
    open_issues = list_open_issues(repo)
    combined = list(sub_issues) + [
        iss for iss in open_issues if iss["number"] not in {s["number"] for s in sub_issues}
    ]
    matched_actions = _match_existing_sub_issues(work_data, combined, canaries)

    round_title = redact_text(build_round_title(work_data), canaries)
    round_body = build_round_body(work_data, canaries, matched_actions)
    _gh_api(
        f"repos/{repo}/issues/{round_issue_number}",
        method="PATCH",
        payload={"title": round_title, "body": round_body},
    )

    pr_comment_url = None
    pr_comment_skipped = False
    fix_prs: list[str] = []
    pr_num = work_data.get("pr_number")
    if pr_num:
        pr_num = int(pr_num)
        issue_nums = [int(a["issue_number"]) for a in matched_actions if a.get("issue_number")]
        fix_prs = find_fix_prs(repo, issue_nums, work_data)
        comment_body = build_pr_summary_comment(
            work_data, f"#{round_issue_number}", matched_actions, canaries, fix_prs=fix_prs
        )
        pr_comment_url, pr_comment_skipped = _post_pr_comment_if_missing(
            repo, pr_num, comment_body, pr_comment_marker(work_data)
        )

    return {
        "repo": repo,
        "round_issue_number": round_issue_number,
        "round_title": round_title,
        "pr_number": pr_num,
        "pr_comment_url": pr_comment_url,
        "pr_comment_skipped": pr_comment_skipped,
        "matched_sub_issues": [a["issue_ref"] for a in matched_actions],
        "fix_prs": fix_prs,
    }


def execute_report_plan(
    round_data: dict[str, Any],
    *,
    repo: str,
) -> dict[str, Any]:
    """Execute the GitHub report plan against the live repository via `gh api`."""
    work_data = dict(round_data)
    if not work_data.get("pr_number"):
        detected = detect_open_pr(work_data.get("branch"), repo=repo)
        if detected is not None:
            work_data["pr_number"] = detected

    existing = list_open_issues(repo)
    open_numbers = {i["number"] for i in existing if is_finding_issue(i)}
    for finding in work_data.get("findings", []):
        if "duplicate_of" in finding and finding["duplicate_of"] not in open_numbers:
            raise ValueError(f"Not an open multidevice-test finding: #{finding['duplicate_of']}")
    plan = build_report_plan(work_data, repo=repo, existing_open_issues=existing)
    canaries = [str(c) for c in work_data.get("canaries", []) if c]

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
                    "fingerprint": fplan.get("fingerprint"),
                    "issue_ref": f"#{num}",
                    "issue_number": int(num),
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
                    "fingerprint": fplan.get("fingerprint"),
                    "issue_ref": f"#{child_num}",
                    "issue_number": int(child_num),
                }
            )

    if executed_findings:
        for action, executed in zip(plan["findings"], executed_findings):
            action["issue_ref"] = executed["issue_ref"]
        linked = build_round_body(work_data, canaries, plan["findings"])
        if linked != plan["round_issue"]["create_payload"]["body"]:
            _gh_api(f"repos/{repo}/issues/{round_number}", method="PATCH", payload={"body": linked})

    # 5. One PR summary comment
    pr_comment_url = None
    pr_comment_skipped = False
    if work_data.get("pr_number"):
        pr_num = int(work_data["pr_number"])
        issue_nums = [int(f["issue_number"]) for f in executed_findings if f.get("issue_number")]
        fix_prs = find_fix_prs(repo, issue_nums, work_data)
        comment_body = build_pr_summary_comment(
            work_data, f"#{round_number}", executed_findings, canaries, fix_prs=fix_prs
        )
        pr_comment_url, pr_comment_skipped = _post_pr_comment_if_missing(
            repo, pr_num, comment_body, pr_comment_marker(work_data)
        )

    return {
        "repo": repo,
        "parent_issue_number": parent_number,
        "round_issue_number": round_number,
        "pr_number": work_data.get("pr_number"),
        "findings": executed_findings,
        "pr_comment_url": pr_comment_url,
        "pr_comment_skipped": pr_comment_skipped,
    }


PASS_STATUSES = {"pass", "passed"}
NON_PASS_OVERALL_STATUSES = {"fail", "failed", "infra_error", "blocked", "skipped"}


def source_round_filed_issue_numbers(source_round_data: dict[str, Any]) -> set[int]:
    """Return the set of positive GitHub issue numbers filed in `source_round_data`."""
    filed = source_round_data.get("filed_issues")
    if not isinstance(filed, dict):
        return set()
    nums: set[int] = set()
    for item in filed.get("issues", []):
        if not isinstance(item, dict):
            continue
        raw_num = item.get("number")
        if raw_num is None and item.get("issue_ref"):
            raw_num = str(item["issue_ref"]).lstrip("#")
        try:
            num = int(raw_num)
        except (TypeError, ValueError):
            continue
        if num > 0:
            nums.add(num)
    return nums


def match_fix_pr_issues(pr_body: str, source_round_data: dict[str, Any]) -> list[int]:
    """Return sorted issue numbers named by Fixes/Closes/Resolves #N in `pr_body`
    restricted to issues filed in `source_round_data`."""
    allowed = source_round_filed_issue_numbers(source_round_data)
    if not allowed or not pr_body:
        return []
    matched = {
        int(m.group(1))
        for m in FIXES_ISSUE_RE.finditer(pr_body)
        if int(m.group(1)) in allowed
    }
    return sorted(matched)


def evaluate_verify_fix_pass(round_data: dict[str, Any]) -> tuple[bool, list[str]]:
    """Evaluate whether a fix-verification round genuinely passed.

    Never returns True when journeys were skipped, omitted, or non-passing.
    """
    reasons: list[str] = []

    overall = str(round_data.get("overall_result") or "").strip().lower()
    if overall in NON_PASS_OVERALL_STATUSES:
        reasons.append(f"overall_result is `{overall}`")

    if round_data.get("budget_stop_reason"):
        reasons.append(f"budget stopped: {round_data['budget_stop_reason']}")

    skipped_list = round_data.get("skipped_journeys")
    if isinstance(skipped_list, list) and skipped_list:
        reasons.append("skipped journeys: " + ", ".join(str(x) for x in skipped_list))

    journeys = [j for j in (round_data.get("journeys") or []) if isinstance(j, dict)]
    explorer_runs = _normalize_explorer_goals(round_data)

    if not journeys and not explorer_runs:
        reasons.append("no journeys executed")
        return False, reasons

    executed_ids: set[str] = set()
    for j in journeys:
        jid = str(j.get("id") or "unknown")
        executed_ids.add(jid)
        status = str(j.get("status") or "unknown").strip().lower()
        if j.get("skipped"):
            reasons.append(f"{jid} was skipped")
        elif status not in PASS_STATUSES:
            reasons.append(f"{jid} status is `{status}`")
        else:
            steps = j.get("steps")
            if isinstance(steps, list):
                for step in steps:
                    if not isinstance(step, dict):
                        continue
                    s_status = str(step.get("status") or "unknown").strip().lower()
                    if step.get("skipped") or s_status not in PASS_STATUSES:
                        reasons.append(
                            f"{jid}/{step.get('step_id', '?')} step status is `{s_status}`"
                        )

    for key in ("requested_journeys", "only"):
        req = round_data.get(key)
        if isinstance(req, str):
            req_ids = [x.strip() for x in req.split(",") if x.strip()]
        elif isinstance(req, list):
            req_ids = [str(x).strip() for x in req if str(x).strip()]
        else:
            req_ids = []
        missing = [jid for jid in req_ids if jid not in executed_ids]
        if missing:
            reasons.append("missing requested journeys: " + ", ".join(missing))

    for goal in explorer_runs:
        g_status = str(goal.get("status") or "unknown").strip().lower()
        if g_status not in PASS_STATUSES:
            reasons.append(f"explorer:{goal['goal']} status is `{g_status}`")

    return len(reasons) == 0, reasons


def verify_fix_comment_marker(pr_number: int, round_data: dict[str, Any]) -> str:
    """Stable HTML comment marker used to avoid duplicate fix-verification comments."""
    ident = str(round_data.get("round_id") or round_data.get("date") or "unknown").strip()
    sha = str(round_data.get("sha") or "unknown").strip()[:12]
    return f"<!-- multidevice-test-verify-fix: pr={int(pr_number)} round={ident} sha={sha} -->"


def build_verify_fix_comment(
    round_data: dict[str, Any],
    source_round_data: dict[str, Any],
    *,
    pr_number: int,
    passed: bool,
    reasons: list[str],
    matched_issues: list[int],
    canaries: list[str],
) -> str:
    """Build the fix-verification pass/fail evidence comment for a PR and matching issues."""
    verdict = "PASS" if passed else "FAIL"
    round_id = str(round_data.get("round_id") or round_data.get("date") or "unknown")
    sha = str(round_data.get("sha") or "unknown")
    branch = round_data.get("branch")
    target = f"PR #{int(pr_number)}" + (f" (`{branch}`)" if branch else "")

    lines = [
        f"## Fix verification {verdict}: PR #{int(pr_number)}",
        "",
        f"- **Result**: `{'pass' if passed else 'fail'}`",
        f"- **Target**: {target} @ `{sha}`",
        f"- **Verification round**: `{round_id}`",
        f"- **Tier**: `{round_data.get('tier', 'unknown')}` · **Coordinator**: `{format_coordinator(round_data)}`",
    ]

    verifies_round = round_data.get("verifies_round")
    source_round_ref = ""
    filed = source_round_data.get("filed_issues")
    if isinstance(filed, dict) and filed.get("round_issue_number"):
        source_round_ref = f" (round issue #{filed['round_issue_number']})"
    if verifies_round:
        lines.append(f"- **Verifies source round**: `{Path(str(verifies_round)).name}`{source_round_ref}")
    elif source_round_ref:
        lines.append(f"- **Source round**:{source_round_ref}")

    if matched_issues:
        lines.append("- **Matched issues**: " + ", ".join(f"#{n}" for n in matched_issues))

    if not passed and reasons:
        lines.append("- **Failure / skip reasons**: " + "; ".join(reasons))

    groups = _classify_journey_groups(round_data)
    if groups:
        lines.extend(["", "### Verification evidence"])
        # Non-passing journeys first, then passing journeys.
        ordered = [g for g in groups if g["section"] != SECTIONS[2]] + [
            g for g in groups if g["section"] == SECTIONS[2]
        ]
        for group in ordered:
            rotations = group["rotations"]
            first_j = rotations[0]["journey"]
            title = (
                f"{first_j['id']} {first_j.get('title', '')} · "
                f"{', '.join(first_j.get('spec_cases', []))} · {group['tier']}"
            )
            rot_status_line = "**Rotations**: " + " · ".join(
                _rotation_label(r["journey"], r["section"]) for r in rotations
            )
            if group["section"] == SECTIONS[2]:
                coords = [str(r["journey"].get("coordinator", "-")) for r in rotations]
                summary_title = f"{title} ({', '.join(coords)})"
                lines.extend(["", f"<details><summary>{html.escape(summary_title)}</summary>", ""])
                lines.append(rot_status_line)
                if not first_j.get("steps") and first_j.get("summary"):
                    lines.append(first_j["summary"])
                for step in first_j.get("steps", []):
                    lines.extend(_step_lines(step, first_j))
                lines.extend(["", "</details>"])
            else:
                lines.extend(["", "#### " + title])
                lines.append(rot_status_line)
                non_pass = [r for r in rotations if r["section"] != SECTIONS[2]] or rotations
                rep_j = non_pass[0]["journey"]
                if rep_j.get("summary"):
                    lines.append(rep_j["summary"])
                steps = rep_j.get("steps", [])
                non_pass_steps = [s for s in steps if str(s.get("status") or "").lower() not in PASS_STATUSES]
                for step in (non_pass_steps or steps):
                    lines.extend(_step_lines(step, rep_j))

    explorer_runs = _normalize_explorer_goals(round_data)
    if explorer_runs:
        lines.extend(["", "### Explorer evidence"])
        for goal in explorer_runs:
            g_title = (
                f"Explorer: {goal['goal']} · {goal.get('status', 'unknown')} · "
                f"{goal.get('steps_taken', '?')} steps · {goal.get('time_to_goal_s', '?')}s"
            )
            if str(goal.get("status") or "").lower() in PASS_STATUSES:
                lines.extend(["", f"<details><summary>{html.escape(g_title)}</summary>", ""])
                lines.extend(_explorer_lines(goal))
                lines.extend(["", "</details>"])
            else:
                lines.extend(["", "#### " + g_title])
                lines.extend(_explorer_lines(goal))

    lines.extend(["", verify_fix_comment_marker(pr_number, round_data)])
    return _body(lines, canaries)


def build_verify_fix_plan(
    round_data: dict[str, Any],
    source_round_data: dict[str, Any],
    *,
    repo: str,
    pr_number: int,
    pr_body: str = "",
) -> dict[str, Any]:
    """Build the pure, deterministic, redacted verify-fix GitHub comment plan."""
    canaries = [str(c) for c in round_data.get("canaries", []) if c]
    passed, reasons = evaluate_verify_fix_pass(round_data)
    matched_issues = match_fix_pr_issues(pr_body, source_round_data)
    comment_body = build_verify_fix_comment(
        round_data,
        source_round_data,
        pr_number=int(pr_number),
        passed=passed,
        reasons=reasons,
        matched_issues=matched_issues,
        canaries=canaries,
    )
    marker = verify_fix_comment_marker(pr_number, round_data)
    new_round_sha = str(round_data.get("sha") or "")

    pr_comment = {
        "pr_number": int(pr_number),
        "endpoint": f"POST /repos/{repo}/issues/{int(pr_number)}/comments",
        "payload": {"body": comment_body},
    }
    issue_comments = [
        {
            "issue_number": num,
            "endpoint": f"POST /repos/{repo}/issues/{num}/comments",
            "payload": {"body": comment_body},
        }
        for num in matched_issues
    ]
    verified_fix_record = {
        "sha": new_round_sha,
        "issues": matched_issues,
        "passed": passed,
    }
    return redact_structure(
        {
            "repo": repo,
            "pr_number": int(pr_number),
            "passed": passed,
            "reasons": reasons,
            "matched_issues": matched_issues,
            "marker": marker,
            "pr_comment": pr_comment,
            "issue_comments": issue_comments,
            "verified_fix_record": verified_fix_record,
        },
        canaries,
    )


def execute_verify_fix(
    round_data: dict[str, Any],
    *,
    repo: str,
    pr_number: int,
    source_round_dir: Path | str | None = None,
) -> dict[str, Any]:
    """Post verify-fix pass/fail evidence to PR #pr_number and matching source-round issues,
    and persist `verified_fixes[str(pr_number)]` in the source round's round.json."""
    if round_data.get("fix_pr") is not None and int(round_data["fix_pr"]) != int(pr_number):
        raise ValueError(
            f"--verify-fix {pr_number} does not match round fix_pr {round_data['fix_pr']}"
        )

    raw_verifies = source_round_dir if source_round_dir is not None else round_data.get("verifies_round")
    if not raw_verifies:
        raise ValueError(
            "New round JSON must include `verifies_round` pointing to the source round directory"
        )
    source_dir = Path(str(raw_verifies))
    source_round_json = source_dir / "round.json"
    if not source_round_json.is_file():
        raise FileNotFoundError(f"Source round.json not found: {source_round_json}")

    source_round_data = json.loads(source_round_json.read_text(encoding="utf-8"))

    pr_info = _gh_api(f"repos/{repo}/pulls/{int(pr_number)}")
    pr_body = str(pr_info.get("body") or "") if isinstance(pr_info, dict) else ""

    plan = build_verify_fix_plan(
        round_data,
        source_round_data,
        repo=repo,
        pr_number=int(pr_number),
        pr_body=pr_body,
    )

    marker = plan["marker"]
    comment_body = plan["pr_comment"]["payload"]["body"]

    pr_comment_url, pr_comment_skipped = _post_pr_comment_if_missing(
        repo, int(pr_number), comment_body, marker
    )

    issue_results: list[dict[str, Any]] = []
    for ic in plan["issue_comments"]:
        iss_num = int(ic["issue_number"])
        url, skipped = _post_pr_comment_if_missing(repo, iss_num, comment_body, marker)
        issue_results.append(
            {
                "issue_number": iss_num,
                "comment_url": url,
                "skipped": skipped,
            }
        )

    verified_fixes = source_round_data.get("verified_fixes")
    if not isinstance(verified_fixes, dict):
        verified_fixes = {}
    verified_fixes[str(int(pr_number))] = plan["verified_fix_record"]
    source_round_data["verified_fixes"] = verified_fixes
    source_round_json.write_text(
        json.dumps(source_round_data, indent=2) + "\n", encoding="utf-8"
    )

    return {
        "repo": repo,
        "pr_number": int(pr_number),
        "verifies_round": str(source_dir),
        "passed": plan["passed"],
        "reasons": plan["reasons"],
        "matched_issues": plan["matched_issues"],
        "pr_comment_url": pr_comment_url,
        "pr_comment_skipped": pr_comment_skipped,
        "issue_comments": issue_results,
        "verified_fix_record": plan["verified_fix_record"],
    }
