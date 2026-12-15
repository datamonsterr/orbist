"""GitHub reporting, sub-issue linking, fingerprint dedupe, and secret redaction."""

from __future__ import annotations

import hashlib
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


def build_round_body(round_data: dict[str, Any], canaries: list[str]) -> str:
    """Build the markdown body for the per-round sub-issue."""
    date_str = round_data.get("date", "unknown")
    sha = round_data.get("sha", "unknown")
    pr_number = round_data.get("pr_number")
    branch = round_data.get("branch", "unknown")
    target = f"PR #{pr_number} (`{branch}`)" if pr_number else f"branch `{branch}`"
    tier = round_data.get("tier", "both")
    coordinator = round_data.get("coordinator", "unassigned")
    overall = round_data.get("overall_result", "unknown")
    partial = bool(round_data.get("partial", False))

    lines = [
        f"## Multi-device test round — {date_str}",
        "",
        f"- **Target**: {target} @ `{sha}`",
        f"- **Tier**: `{tier}`",
        f"- **Coordinator**: `{coordinator}`",
        f"- **Partial**: `{'yes' if partial else 'no'}`",
        f"- **Overall result**: `{overall}`",
    ]
    if round_data.get("budget_stop_reason"):
        lines.append(f"- **Budget stop**: {round_data['budget_stop_reason']}")

    lines.extend(["", "### Per-case summary", "", "| Case | Status | Journeys |", "| --- | --- | --- |"])
    case_summary = round_data.get("case_summary", {})
    if case_summary:
        for case_id in sorted(case_summary.keys()):
            entry = case_summary[case_id]
            jids = ", ".join(entry.get("journeys", []))
            lines.append(f"| {case_id} | `{entry.get('status', 'unknown')}` | {jids} |")
    else:
        lines.append("| (none) | - | - |")

    lines.extend(["", "### Journeys tested", "", "| Journey | Cases | Tier | Status | Notes |", "| --- | --- | --- | --- | --- |"])
    for j in round_data.get("journeys", []):
        cases = ", ".join(j.get("spec_cases", []))
        lines.append(
            f"| {j.get('id')} | {cases} | {j.get('tier', '-')} | `{j.get('status', 'unknown')}` | {j.get('summary', '')} |"
        )

    return redact_text("\n".join(lines), canaries)


def build_finding_body(finding: dict[str, Any], canaries: list[str]) -> tuple[str, str]:
    """Build the bug/ux sub-issue markdown body + fingerprint."""
    fp = compute_fingerprint(finding)
    evidence_lines = finding.get("evidence", [])
    if isinstance(evidence_lines, list):
        evidence_block = "\n".join(str(x) for x in evidence_lines)
    else:
        evidence_block = str(evidence_lines)

    body = "\n".join(
        [
            f"**Case**: {finding.get('case', 'unknown')}",
            f"**Journey**: {finding.get('journey_id', 'unknown')}",
            "",
            "### What was tested",
            str(finding.get("what_was_tested", "Not provided.")),
            "",
            "### Repro",
            str(finding.get("repro", "Not provided.")),
            "",
            "### Evidence",
            "```text",
            evidence_block or "(no log lines attached)",
            "```",
            "",
            "### Root cause",
            str(finding.get("root_cause", "TBD (triage pending)")),
            "",
            "### Proposed fix",
            str(finding.get("proposed_fix", "TBD (triage pending)")),
            "",
            "### Verify",
            str(finding.get("verify", "Rerun failed journey via scripts/run-round --rerun-failed")),
            "",
            f"<!-- multidevice-test-fingerprint: {fp} -->",
        ]
    )
    return redact_text(body, canaries), fp


def labels_for_finding(finding: dict[str, Any], *, partial: bool = False) -> list[str]:
    """Compute required GitHub labels for a bug/ux finding."""
    kind = str(finding.get("kind", "bug")).lower()
    labels = ["multidevice-test", "ux" if kind == "ux" else "bug"]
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

    return redact_text("\n".join(lines), canaries)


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
    round_body = build_round_body(round_data, canaries)
    round_labels = ["multidevice-test"] + (["partial"] if partial else [])

    finding_plans: list[dict[str, Any]] = []
    for finding in round_data.get("findings", []):
        if finding.get("failure_class") != FAILURE_PRODUCT:
            if _is_infra(finding):
                continue
            matches = [
                journey for journey in round_data.get("journeys", [])
                if journey.get("id") == finding.get("journey_id")
                and (not finding.get("tier") or journey.get("tier") == finding["tier"])
            ]
            if any(map(_is_infra, matches)) and not any(
                j.get("status") in ("fail", "failed") and not _is_infra(j) for j in matches
            ):
                continue
        body, fp = build_finding_body(finding, canaries)
        labels = labels_for_finding(finding, partial=partial)
        required_labels.update(labels)
        title = redact_text(
            f"[{finding.get('case', 'CASE')}] {finding.get('title', 'Untitled finding')}",
            canaries,
        )

        if fp in existing_by_fp:
            matched = existing_by_fp[fp]
            comment_body = redact_text(
                f"Still reproduces in {round_title}.\n\nEvidence:\n```text\n"
                + "\n".join(str(x) for x in finding.get("evidence", []))
                + "\n```",
                canaries,
            )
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
            "body": round_body,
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
