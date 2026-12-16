"""Validation and merging of explorer and triage outputs into round.json."""

from __future__ import annotations

import json
from pathlib import Path
import re
from typing import Any

from .budgets import environment_fix, normalize_reason
from .redaction import redact_structure

VALID_EXPLORER_STATUSES: frozenset[str] = frozenset({"pass", "fail", "blocked"})
VALID_FRICTION_KINDS: frozenset[str] = frozenset({"ux", "bug", "docs"})
VALID_SEVERITIES: frozenset[str] = frozenset({"critical", "high", "medium", "low"})
VALID_TRIAGE_KINDS: frozenset[str] = frozenset({"bug", "ux"})
VALID_FAILURE_CLASSES: frozenset[str] = frozenset({"product", "infra", "environment"})

_CASE_ID_RE = re.compile(r"\b([IN]\d{2})\b")


class FindingsValidationError(ValueError):
    """Raised when an explorer or triage output fails schema validation."""


def normalize_title(title: str) -> str:
    title = re.sub(r"^\s*\[[^]]+\]\s*", "", title).lower()
    words = re.findall(r"[^\W_]+", title)
    return " ".join(w for w in words if w not in {"a", "an", "the", "of", "to", "in", "for", "on", "is"})


def _finding_title(item, source):
    if "duplicate_of" in item:
        number = item["duplicate_of"]
        if type(number) is not int or number <= 0:
            raise FindingsValidationError(f"{source}: duplicate_of must be a positive issue number")
        if not item.get("title"):
            return f"Duplicate of #{number}"
    title = item.get("title")
    if not isinstance(title, str) or not title.strip():
        raise FindingsValidationError(f"{source}: missing non-empty 'title'")
    return title.strip()


def _extract_case_id(explicit: Any, expected_text: str) -> str:
    if isinstance(explicit, str) and explicit.strip():
        return explicit.strip().upper()
    match = _CASE_ID_RE.search(expected_text or "")
    if match:
        return match.group(1).upper()
    return "UX"


def _classification(item, source):
    fc = str(item.get("failure_class", "product")).strip().lower()
    if fc not in VALID_FAILURE_CLASSES:
        raise FindingsValidationError(f"{source}: invalid failure_class {fc!r}")
    fields = {}
    if "harness_induced" in item:
        if not isinstance(item["harness_induced"], bool):
            raise FindingsValidationError(f"{source}: harness_induced must be a boolean")
        fields["harness_induced"] = item["harness_induced"]
    if "root_cause_key" in item:
        key = item["root_cause_key"]
        if not isinstance(key, str) or not re.search("[a-z0-9]", key, re.I):
            raise FindingsValidationError(f"{source}: invalid root_cause_key")
        fields["root_cause_key"] = re.sub("[^a-z0-9]+", "-", key.lower()).strip("-")
    fix = environment_fix(" ".join(str(item.get(k, "")) for k in ("title", "what_happened", "root_cause")))
    if fix or fc == "environment":
        fields["fix"] = item.get("fix") or fix or item.get("proposed_fix") or item.get("expected")
        if fix == "unlock thinkbook":
            fields["root_cause_key"] = "thinkbook-session-locked"
        fc = "environment"
    return dict(fields, failure_class=fc)


def validate_explorer_output(
    data: dict[str, Any],
    *,
    source: str = "<explorer>",
    default_goal: str | None = None,
) -> dict[str, Any]:
    """Validate an explorer `findings.json` object and return a normalized copy."""
    if not isinstance(data, dict):
        raise FindingsValidationError(f"{source}: explorer output must be a JSON object")

    goal = str(data.get("goal") or default_goal or "").strip()
    if not goal:
        raise FindingsValidationError(f"{source}: missing non-empty 'goal'")

    status = str(data.get("status", "")).strip().lower()
    if status not in VALID_EXPLORER_STATUSES:
        raise FindingsValidationError(
            f"{source}: 'status' must be one of {sorted(VALID_EXPLORER_STATUSES)}, got '{status}'"
        )

    steps_taken = data.get("steps_taken")
    if isinstance(steps_taken, bool) or not isinstance(steps_taken, int) or steps_taken < 0:
        raise FindingsValidationError(f"{source}: 'steps_taken' must be a non-negative integer")

    time_to_goal = data.get("time_to_goal_s")
    if (
        isinstance(time_to_goal, bool)
        or not isinstance(time_to_goal, (int, float))
        or time_to_goal < 0
    ):
        raise FindingsValidationError(f"{source}: 'time_to_goal_s' must be a non-negative number")

    raw_friction = data.get("friction")
    if not isinstance(raw_friction, list):
        raise FindingsValidationError(f"{source}: 'friction' must be a list")

    validated_friction: list[dict[str, Any]] = []
    for idx, item in enumerate(raw_friction):
        if not isinstance(item, dict):
            raise FindingsValidationError(f"{source}: friction[{idx}] must be an object")
        kind = str(item.get("kind", "")).strip().lower()
        if kind not in VALID_FRICTION_KINDS:
            raise FindingsValidationError(
                f"{source}: friction[{idx}].kind must be one of {sorted(VALID_FRICTION_KINDS)}"
            )
        severity = str(item.get("severity", "")).strip().lower()
        if severity not in VALID_SEVERITIES:
            raise FindingsValidationError(
                f"{source}: friction[{idx}].severity must be one of {sorted(VALID_SEVERITIES)}"
            )
        for req in ("what_happened", "expected"):
            if not isinstance(item.get(req), str) or not item[req].strip():
                raise FindingsValidationError(
                    f"{source}: friction[{idx}] missing non-empty '{req}'"
                )
        ev = []
        for field in ("evidence", "evidence_refs"):
            refs = item.get(field, [])
            if isinstance(refs, str):
                refs = [refs]
            if not isinstance(refs, list) or not all(isinstance(x, str) for x in refs):
                raise FindingsValidationError(
                    f"{source}: friction[{idx}].{field} must be a list of strings"
                )
            ev.extend(refs)
        validated_friction.append(
            {
                "kind": kind,
                "severity": severity,
                "title": _finding_title(item, source),
                **({"duplicate_of": item["duplicate_of"]} if "duplicate_of" in item else {}),
                "what_happened": item["what_happened"].strip(),
                "expected": item["expected"].strip(),
                "case": _extract_case_id(item.get("case"), item["expected"]),
                "evidence": [x.strip() for x in ev if x.strip()],
                **_classification(item, source),
            }
        )

    screenshots = data.get("screenshots", [])
    if not isinstance(screenshots, list) or not all(isinstance(s, str) for s in screenshots):
        raise FindingsValidationError(f"{source}: 'screenshots' must be a list of strings")

    transcript = str(data.get("transcript") or f"explore/{goal}/transcript.jsonl").strip()
    out: dict[str, Any] = {
        "goal": goal,
        "status": status,
        "steps_taken": steps_taken,
        "time_to_goal_s": time_to_goal,
        "transcript": transcript,
        "screenshots": screenshots,
        "friction": validated_friction,
    }
    if isinstance(data.get("hosts"), list) and all(isinstance(h, str) for h in data["hosts"]):
        out["hosts"] = list(data["hosts"])
    for opt in ("persona", "brief_excerpt", "goal_title"):
        if isinstance(data.get(opt), str) and data[opt].strip():
            out[opt] = data[opt].strip()
    return out


def validate_triage_finding(
    data: dict[str, Any],
    *,
    source: str = "<triage>",
) -> dict[str, Any]:
    """Validate a single triage finding dict and return a normalized copy."""
    if not isinstance(data, dict):
        raise FindingsValidationError(f"{source}: triage finding must be a JSON object")

    kind = str(data.get("kind", "")).strip().lower()
    if kind not in VALID_TRIAGE_KINDS:
        raise FindingsValidationError(
            f"{source}: 'kind' must be one of {sorted(VALID_TRIAGE_KINDS)}, got '{kind}'"
        )

    for req in (
        "case",
        "journey_id",
        "what_was_tested",
        "repro",
        "root_cause",
        "proposed_fix",
        "verify",
    ):
        if not isinstance(data.get(req), str) or not data[req].strip():
            raise FindingsValidationError(f"{source}: missing non-empty '{req}'")

    ev = data.get("evidence")
    if isinstance(ev, str):
        ev = [ev] if ev.strip() else []
    if not isinstance(ev, list) or not all(isinstance(x, str) for x in ev):
        raise FindingsValidationError(f"{source}: 'evidence' must be a list of strings")

    needs_decision = data.get("needs_decision", False)
    if not isinstance(needs_decision, bool):
        raise FindingsValidationError(f"{source}: 'needs_decision' must be a boolean")

    out = dict(data)
    out["kind"] = kind
    out["case"] = data["case"].strip().upper()
    out["journey_id"] = data["journey_id"].strip()
    out["title"] = _finding_title(data, source)
    out["evidence"] = [x.strip() for x in ev if x.strip()]
    out.update(_classification(data, source))
    out["needs_decision"] = needs_decision
    out.setdefault("source", "triage")
    return out


def explorer_friction_to_findings(explorer_run: dict[str, Any]) -> list[dict[str, Any]]:
    """Convert validated explorer friction items into round.json finding entries."""
    goal = explorer_run["goal"]
    transcript = explorer_run.get("transcript", "")
    findings: list[dict[str, Any]] = []
    for item in explorer_run.get("friction", []):
        ev = list(item.get("evidence", []))
        if transcript and not any(transcript in ref for ref in ev):
            ev.append(f"transcript: {transcript}")
        kind = "bug" if item["kind"] == "bug" else "ux"
        tags = ["explorer"]
        if item["kind"] == "docs":
            tags.append("docs")
        findings.append(
            {
                "source": "explorer",
                "goal": goal,
                "kind": kind,
                "original_kind": item["kind"],
                "severity": item["severity"],
                "tags": tags,
                "case": item["case"],
                "journey_id": f"EXPLORE-{goal}",
                "title": item["title"],
                **({"duplicate_of": item["duplicate_of"]} if "duplicate_of" in item else {}),
                "what_was_tested": f"New-user explorer goal '{goal}' (status={explorer_run['status']}, steps={explorer_run['steps_taken']}).",
                "repro": f"Run explorer goal '{goal}' using public docs and CLI --help; see {transcript}.",
                "evidence": ev,
                "root_cause": item["what_happened"],
                "proposed_fix": f"Match expected user behavior: {item['expected']}",
                "verify": f"Re-run explorer goal '{goal}' and confirm friction no longer occurs.",
                "needs_decision": False,
                **_classification(item, goal),
            }
        )
    return findings


def _error_signature(finding):
    # Evidence can contain inline stderr or just references with the error quoted in root_cause.
    evidence = finding.get("evidence", [])
    if isinstance(evidence, str):
        evidence = [evidence]
    texts = [*evidence, finding.get("root_cause") or ""]
    for text in texts:
        loader = re.search(r"""\bversion\s+[`'"]?(GLIBC_[0-9.]+)['"]?\s+not found\b""", text)
        if loader:
            return f"{loader[1]} not found"
    for text in texts:
        for line in text.splitlines():
            if "path must be shorter than sun_len" in line.lower():
                return "path must be shorter than sun_len"
            match = re.search(r"\b(?:stderr|error|fatal|panic)\b[:\]]?\s+(.+)", line, re.I)
            if match:
                detail = re.sub(r"^(?:\[hosts\] )?error:\s*", "", match[1], flags=re.I)
                return normalize_reason(detail.strip("` ."))
    return ""


def _keys(finding):
    for title in [finding.get("title"), *finding.get("titles", [])]:
        if title:
            yield ("title", normalize_title(title))
    for field in ("duplicate_of", "root_cause_key"):
        if finding.get(field):
            yield (field, finding[field])
    signature = _error_signature(finding)
    if signature:
        yield ("error", signature)


def _merge_finding(target, finding):
    if target.get("source") == "explorer" and finding.get("source") != "explorer":
        # Triage can arrive after an explorer-only merge. Preserve its repro and fix.
        explorer = target.copy()
        target.clear()
        target.update(finding)
        finding = explorer
    if finding.get("duplicate_of") and target.get("duplicate_of") not in (None, finding["duplicate_of"]):
        raise FindingsValidationError(f"Conflicting duplicate_of values for {target.get('title')!r}")
    if finding.get("harness_induced"):
        target["harness_induced"] = True
    if finding.get("failure_class") == "environment":
        target.update(failure_class="environment", fix=finding.get("fix"))
    elif finding.get("failure_class") == "infra" and target.get("failure_class") != "environment":
        target["failure_class"] = "infra"
    if finding.get("root_cause_key"):
        target.setdefault("root_cause_key", finding["root_cause_key"])
    for field in ("title", "fingerprint"):
        plural = field + "s"
        values = [v for entry in (target, finding)
                  for v in [entry.get(field), *entry.get(plural, [])] if v]
        if len(set(values)) > 1:
            target[plural] = list(dict.fromkeys(values))
        elif values:
            target.setdefault(field, values[0])
    for key in ("evidence", "evidence_refs", "artifacts", "goals"):
        values = []
        for entry in (target, finding):
            refs = entry.get(key, [])
            values.extend([refs] if isinstance(refs, str) else refs)
            if key == "goals" and entry.get("goal"):
                values.append(entry["goal"])
        if values:
            target[key] = list(dict.fromkeys(values))
    if finding.get("duplicate_of"):
        target["duplicate_of"] = finding["duplicate_of"]
    if finding.get("needs_decision"):
        target["needs_decision"] = True


def merge_into_round(
    round_data: dict[str, Any],
    *,
    triage_findings: list[dict[str, Any]] = (),
    explorer_runs: list[dict[str, Any]] = (),
) -> tuple[dict[str, Any], dict[str, int]]:
    """Merge validated triage findings and explorer runs into `round_data` (redacted)."""
    canaries = [str(c) for c in round_data.get("canaries", []) if c]
    merged = json.loads(json.dumps(round_data))

    existing_runs: list[dict[str, Any]] = list(merged.get("explorer_runs", []))
    runs_by_goal = {r.get("goal"): i for i, r in enumerate(existing_runs) if r.get("goal")}
    explorer_added = 0
    for run in explorer_runs:
        redacted_run = redact_structure(run, canaries)
        goal = redacted_run["goal"]
        if goal in runs_by_goal:
            existing_runs[runs_by_goal[goal]] = redacted_run
        else:
            runs_by_goal[goal] = len(existing_runs)
            existing_runs.append(redacted_run)
        explorer_added += 1
    if existing_runs:
        merged["explorer_runs"] = existing_runs

    existing = merged.get("findings", [])
    incoming = list(triage_findings)
    for run in explorer_runs:
        incoming.extend(explorer_friction_to_findings(run))

    findings = existing + redact_structure(incoming, canaries)
    # A later record can connect two earlier groups by different aliases.
    groups = {}
    aliases = {}
    for index, finding in enumerate(findings):
        fields = _classification(finding, "finding")
        if "failure_class" not in finding and fields["failure_class"] == "product":
            del fields["failure_class"]  # Preserve implicit class for journey-based reporting.
        finding.update(fields)
        keys = set(_keys(finding))
        matches = sorted({aliases[k] for k in keys if k in aliases})
        primary = matches[0] if matches else index
        if matches:
            for other in matches[1:]:
                _merge_finding(groups[primary], groups.pop(other))
                keys.update(k for k, group in aliases.items() if group == other)
            _merge_finding(groups[primary], finding)
        else:
            groups[primary] = finding
        aliases.update(dict.fromkeys(keys, primary))

    added = sum(index >= len(existing) for index in groups)
    merged["findings"] = list(groups.values())
    stats = {
        "explorer_runs_merged": explorer_added,
        "findings_added": added,
        "findings_deduped": len(findings) - len(groups),
        "total_findings": len(groups),
        "total_explorer_runs": len(existing_runs),
    }
    return merged, stats


def load_triage_file(path: Path) -> list[dict[str, Any]]:
    raw = json.loads(path.read_text(encoding="utf-8"))
    if isinstance(raw, list):
        return [
            validate_triage_finding(item, source=f"{path.name}[{i}]")
            for i, item in enumerate(raw)
        ]
    return [validate_triage_finding(raw, source=path.name)]


def load_explorer_file(path: Path) -> dict[str, Any]:
    raw = json.loads(path.read_text(encoding="utf-8"))
    default_goal = path.parent.name if path.parent.name != "explore" else None
    ws_path = path.parent / "workspace.json"
    if isinstance(raw, dict) and ws_path.is_file():
        try:
            ws = json.loads(ws_path.read_text(encoding="utf-8"))
            if "hosts" not in raw and isinstance(ws.get("hosts"), list):
                raw["hosts"] = ws["hosts"]
            if "goal_title" not in raw and ws.get("goal_title"):
                raw["goal_title"] = ws["goal_title"]
        except (OSError, json.JSONDecodeError):
            pass
    run = validate_explorer_output(raw, source=str(path), default_goal=default_goal)
    if any(item.get("root_cause_key") == "thinkbook-session-locked" for item in run["friction"]):
        return run
    transcript = path.parent / "transcript.jsonl"
    if transcript.is_file() and not transcript.is_symlink():
        with transcript.open(encoding="utf-8") as lines:
            for line in lines:
                try:
                    event = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if (isinstance(event, dict) and event.get("kind") == "screenshot"
                        and event.get("failure_class") == "environment"):
                    run["friction"].append({
                        "kind": "ux", "severity": "low", "case": "UX", "evidence": [],
                        "title": "Thinkbook screenshot blocked", "what_happened": "blocked: needs_human (unlock)",
                        "expected": "unlock thinkbook", "failure_class": "environment",
                        "root_cause_key": "thinkbook-session-locked",
                    })
                    break
    return run
