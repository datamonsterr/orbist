"""Journey loading, schema validation, and discovery-based resolution."""

from __future__ import annotations

import json
import re
import shlex
from pathlib import Path
from typing import Any

REQUIRED_JOURNEY_FIELDS: tuple[str, ...] = (
    "id",
    "title",
    "spec_cases",
    "tiers",
    "required_commands",
    "needs_human",
    "timeout_seconds",
    "steps",
)

VALID_TIERS: frozenset[str] = frozenset({"containers", "real"})
VALID_STEP_ACTIONS: frozenset[str] = frozenset(
    {"exec", "netfault", "phone", "install", "collect_logs", "human"}
)
DISCOVER_PREFIX = "discover:"
BASE_PORT = 14000
PORTS_PER_JOURNEY = 10
PORTS_PER_ROTATION = 200
UNRESOLVED_PLACEHOLDER_RE = re.compile(r"\{([a-zA-Z_][a-zA-Z0-9_]*)\}")


class JourneyValidationError(ValueError):
    """Raised when a journey definition fails schema validation."""


def validate_journey(data: dict[str, Any], source: str = "<memory>") -> dict[str, Any]:
    """Validate a single journey definition dictionary."""
    if not isinstance(data, dict):
        raise JourneyValidationError(f"{source}: journey must be a JSON object")

    missing = [f for f in REQUIRED_JOURNEY_FIELDS if f not in data]
    if missing:
        raise JourneyValidationError(
            f"{source}: missing required fields: {', '.join(missing)}"
        )

    if not isinstance(data["id"], str) or not data["id"].strip():
        raise JourneyValidationError(f"{source}: 'id' must be a non-empty string")
    if not isinstance(data["title"], str) or not data["title"].strip():
        raise JourneyValidationError(f"{source}: 'title' must be a non-empty string")
    if (
        not isinstance(data["spec_cases"], list)
        or not data["spec_cases"]
        or not all(isinstance(c, str) and c.strip() for c in data["spec_cases"])
    ):
        raise JourneyValidationError(
            f"{source}: 'spec_cases' must be a non-empty list of case IDs"
        )
    if (
        not isinstance(data["tiers"], list)
        or not data["tiers"]
        or not all(t in VALID_TIERS for t in data["tiers"])
    ):
        raise JourneyValidationError(
            f"{source}: 'tiers' must be a non-empty subset of {sorted(VALID_TIERS)}"
        )
    if not isinstance(data["required_commands"], list) or not all(
        isinstance(c, str) and c.strip() for c in data["required_commands"]
    ):
        raise JourneyValidationError(
            f"{source}: 'required_commands' must be a list of command names"
        )
    if not isinstance(data["needs_human"], bool):
        raise JourneyValidationError(f"{source}: 'needs_human' must be a boolean")
    if "human_tiers" in data and (
        not data["needs_human"]
        or not isinstance(data["human_tiers"], list)
        or not data["human_tiers"]
        or not all(t in data["tiers"] for t in data["human_tiers"])
    ):
        raise JourneyValidationError(
            f"{source}: 'human_tiers' needs needs_human and a non-empty subset of the journey tiers"
        )
    if not isinstance(data["timeout_seconds"], int) or data["timeout_seconds"] <= 0:
        raise JourneyValidationError(
            f"{source}: 'timeout_seconds' must be a positive integer"
        )
    if not isinstance(data["steps"], list) or not data["steps"]:
        raise JourneyValidationError(f"{source}: 'steps' must be a non-empty list")

    for idx, step in enumerate(data["steps"]):
        if not isinstance(step, dict):
            raise JourneyValidationError(f"{source}: step[{idx}] must be an object")
        for req in ("id", "action", "description"):
            if not isinstance(step.get(req), str) or not step[req].strip():
                raise JourneyValidationError(
                    f"{source}: step[{idx}] missing non-empty '{req}'"
                )
        if "tiers" in step and (
            not isinstance(step["tiers"], list)
            or not step["tiers"]
            or not all(t in data["tiers"] for t in step["tiers"])
        ):
            raise JourneyValidationError(
                f"{source}: step[{idx}] 'tiers' must be a non-empty subset of the journey tiers"
            )
        if step["action"] not in VALID_STEP_ACTIONS:
            raise JourneyValidationError(
                f"{source}: step[{idx}] invalid action '{step['action']}'"
            )
        if step["action"] == "exec":
            cmd = step.get("command")
            if not isinstance(cmd, list) or not cmd or not all(isinstance(x, str) for x in cmd):
                raise JourneyValidationError(
                    f"{source}: step[{idx}] exec step requires non-empty 'command' list"
                )
        if "background" in step:
            if not isinstance(step["background"], bool):
                raise JourneyValidationError(
                    f"{source}: step[{idx}] 'background' must be a boolean"
                )
            if step["background"] and step["action"] != "exec":
                raise JourneyValidationError(
                    f"{source}: step[{idx}] 'background' is only supported on exec steps"
                )
        if "ready_regex" in step:
            if not isinstance(step["ready_regex"], str) or not step["ready_regex"].strip():
                raise JourneyValidationError(
                    f"{source}: step[{idx}] 'ready_regex' must be a non-empty string"
                )
            try:
                re.compile(step["ready_regex"])
            except re.error as exc:
                raise JourneyValidationError(
                    f"{source}: step[{idx}] invalid 'ready_regex': {exc}"
                ) from exc
        if "ready_timeout_seconds" in step:
            if not isinstance(step["ready_timeout_seconds"], int) or step["ready_timeout_seconds"] <= 0:
                raise JourneyValidationError(
                    f"{source}: step[{idx}] 'ready_timeout_seconds' must be a positive integer"
                )
        if "capture" in step:
            cap = step["capture"]
            if not isinstance(cap, dict) or not cap:
                raise JourneyValidationError(
                    f"{source}: step[{idx}] 'capture' must be a non-empty object"
                )
            for cname, cpat in cap.items():
                if not isinstance(cname, str) or not re.fullmatch(r"[a-zA-Z_][a-zA-Z0-9_]*", cname):
                    raise JourneyValidationError(
                        f"{source}: step[{idx}] invalid capture name '{cname}'"
                    )
                if not isinstance(cpat, str) or not cpat.strip():
                    raise JourneyValidationError(
                        f"{source}: step[{idx}] capture '{cname}' pattern must be a non-empty string"
                    )
                try:
                    re.compile(cpat)
                except re.error as exc:
                    raise JourneyValidationError(
                        f"{source}: step[{idx}] capture '{cname}' invalid regex: {exc}"
                    ) from exc

    return data


def load_journeys(journeys_dir: Path) -> list[dict[str, Any]]:
    """Load and validate all JSON journey definitions from `journeys_dir`."""
    if not journeys_dir.is_dir():
        raise JourneyValidationError(f"journeys directory not found: {journeys_dir}")

    loaded: list[dict[str, Any]] = []
    seen_ids: set[str] = set()
    for path in sorted(journeys_dir.glob("*.json")):
        try:
            raw = json.loads(path.read_text(encoding="utf-8"))
        except json.JSONDecodeError as exc:
            raise JourneyValidationError(f"{path.name}: invalid JSON: {exc}") from exc
        journey = validate_journey(raw, source=path.name)
        jid = journey["id"]
        if jid in seen_ids:
            raise JourneyValidationError(f"{path.name}: duplicate journey id '{jid}'")
        seen_ids.add(jid)
        journey["_file"] = path.name
        loaded.append(journey)
    return loaded


def _command_key_from_argv(argv: list[str], discovered_commands: dict[str, Any]) -> str | None:
    """Find the longest matching discovered command key for an argv list."""
    if not argv:
        return None
    # Try longest prefix up to 3 tokens (e.g. 'orbist-headless coordinator').
    max_len = min(3, len(argv))
    for length in range(max_len, 0, -1):
        candidate = " ".join(argv[:length])
        if candidate in discovered_commands:
            return candidate
    return None


def resolve_journey(
    journey: dict[str, Any],
    discovered_commands: dict[str, dict[str, Any]],
) -> dict[str, Any]:
    """Check a journey's required_commands and `discover:` flags against preflight discovery.

    Returns a resolution dict:
    - status: "ready" | "not-implemented" | "stale"
    - missing_commands: list[str]
    - unresolved_flags: list[dict]
    - resolved_steps: list[dict] (with `discover:--flag` stripped to `--flag` when valid)
    """
    missing_commands = [
        cmd for cmd in journey["required_commands"] if cmd not in discovered_commands
    ]
    if missing_commands:
        return {
            "id": journey["id"],
            "status": "not-implemented",
            "missing_commands": missing_commands,
            "unresolved_flags": [],
            "resolved_steps": journey["steps"],
        }

    unresolved_flags: list[dict[str, str]] = []
    resolved_steps: list[dict[str, Any]] = []

    for step in journey["steps"]:
        step_copy = dict(step)
        if step.get("action") == "exec" and isinstance(step.get("command"), list):
            argv = list(step["command"])
            cmd_key = _command_key_from_argv(argv, discovered_commands)
            known_opts = set(
                discovered_commands.get(cmd_key, {}).get("options", [])
                if cmd_key
                else []
            )
            new_argv: list[str] = []
            for token in argv:
                if token.startswith(DISCOVER_PREFIX):
                    raw_flag = token[len(DISCOVER_PREFIX) :]
                    flag_name = raw_flag.split("=", 1)[0]
                    if cmd_key is None or flag_name not in known_opts:
                        unresolved_flags.append(
                            {
                                "step_id": step["id"],
                                "command": cmd_key or (argv[0] if argv else ""),
                                "flag": flag_name,
                            }
                        )
                    new_argv.append(raw_flag)
                else:
                    new_argv.append(token)
            step_copy["command"] = new_argv
        resolved_steps.append(step_copy)

    status = "stale" if unresolved_flags else "ready"
    return {
        "id": journey["id"],
        "status": status,
        "missing_commands": [],
        "unresolved_flags": unresolved_flags,
        "resolved_steps": resolved_steps,
    }


def filter_journeys(
    journeys: list[dict[str, Any]],
    *,
    tier: str | None = None,
    only: list[str] | None = None,
    rerun_failed_ids: set[str] | None = None,
) -> list[dict[str, Any]]:
    """Filter journeys by tier, `--only` IDs, and/or `--rerun-failed` IDs."""
    only_set = {item.strip().upper() for item in only if item.strip()} if only else None
    rerun_set = {item.upper() for item in rerun_failed_ids} if rerun_failed_ids is not None else None

    result: list[dict[str, Any]] = []
    for journey in journeys:
        jid = journey["id"].upper()
        if tier and tier != "both" and tier not in journey["tiers"]:
            continue
        if only_set is not None and jid not in only_set:
            continue
        if rerun_set is not None and jid not in rerun_set:
            continue
        result.append(journey)
    return result


def format_command_preview(argv: list[str]) -> str:
    """Format an argv list safely for dry-run and report display."""
    return " ".join(shlex.quote(arg) for arg in argv)


def allocate_journey_ports(
    journey_index: int,
    rotation_index: int = 0,
    *,
    base_port: int = BASE_PORT,
) -> dict[str, str]:
    """Deterministically allocate a non-overlapping block of ports per journey & rotation."""
    base = base_port + rotation_index * PORTS_PER_ROTATION + journey_index * PORTS_PER_JOURNEY
    ports = {
        "port_base": str(base),
        "coordinator_port": str(base),
        "worker_port": str(base + 1),
        "standby_port": str(base + 2),
        "witness_port": str(base + 3),
        "remote_port": str(base + 4),
        "extra_port": str(base + 5),
    }
    for offset in range(PORTS_PER_JOURNEY):
        ports[f"port_{offset}"] = str(base + offset)
    return ports


def find_unresolved_placeholders(values: list[str] | str) -> list[str]:
    """Return sorted unique unresolved `{name}` placeholders found in `values`."""
    items = [values] if isinstance(values, str) else list(values)
    found: set[str] = set()
    for item in items:
        for match in UNRESOLVED_PLACEHOLDER_RE.finditer(item):
            found.add("{" + match.group(1) + "}")
    return sorted(found)


def extract_captures(
    capture_spec: dict[str, str],
    stdout: str,
    context: dict[str, str] | None = None,
) -> tuple[dict[str, str], list[str]]:
    """Extract named values from `stdout` using regexes in `capture_spec`.

    Returns `(captured_dict, error_messages)`.
    """
    captured: dict[str, str] = {}
    errors: list[str] = []
    ctx = context or {}
    for name, raw_pattern in capture_spec.items():
        pattern = raw_pattern
        for key, val in ctx.items():
            pattern = pattern.replace(f"{{{key}}}", val)
        unresolved = find_unresolved_placeholders(pattern)
        if unresolved:
            errors.append(
                f"capture '{name}' has unresolved placeholder(s): {', '.join(unresolved)}"
            )
            continue
        match = re.search(pattern, stdout, re.MULTILINE)
        if not match:
            errors.append(f"capture '{name}' regex {pattern!r} did not match stdout")
            continue
        gd = match.groupdict()
        if name in gd and gd[name] is not None:
            val = gd[name]
        elif gd:
            val = next((v for v in gd.values() if v is not None), match.group(0))
        elif match.lastindex:
            val = match.group(1)
        else:
            val = match.group(0)
        captured[name] = val.strip()
    return captured, errors


def human_tiers(journey: dict[str, Any]) -> list[str]:
    """Tiers on which the journey waits for a person; other tiers run its automated steps."""
    if not journey["needs_human"]:
        return []
    return list(journey.get("human_tiers", journey["tiers"]))
