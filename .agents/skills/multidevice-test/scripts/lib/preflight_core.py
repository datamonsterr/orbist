"""Preflight discovery and readiness gate for multidevice-test.

Recursively discovers subcommands and options from built Orbist binaries'
`--help` output, parses the target checkout's `docs/acceptance.md`, and
evaluates the multi-device readiness gate.
"""

from __future__ import annotations

import re
import subprocess
from pathlib import Path
from typing import Any

from .workspace import has_bin, workspace_packages

REQUIRED_CASES: tuple[str, ...] = (
    "I07",
    "N02",
    "N03",
    "N05",
    "N06",
    "N08",
    "N10",
    "N11",
    "N12",
)

CORE_BINARIES: tuple[str, ...] = (
    "orbist-headless",
    "orbist",
    "orbist-mobile",
)

# Minimum core subcommands expected on orbist-headless for multi-device readiness.
REQUIRED_HEADLESS_SUBCOMMANDS: tuple[str, ...] = (
    "coordinator",
    "worker",
    "standby",
    "witness",
)

_CASE_ROW_RE = re.compile(
    r"^\|\s*\[([A-Z]\d+)\]\([^)]*\)\s*\|\s*(.*?)\s*\|\s*(.*?)\s*\|$"
)
_MD_LINK_RE = re.compile(r"\[([^\]]+)\]\(([^)]+)\)")
_OPTION_RE = re.compile(r"(--[a-zA-Z0-9][a-zA-Z0-9-]*)")
_SHORT_OPTION_RE = re.compile(r"(?:^|[\s,])(-[a-zA-Z])(?:\s|,|$)")


def parse_help_output(text: str) -> dict[str, Any]:
    """Parse clap-style or custom Orbist `--help` text into usage, subcommands, and options."""
    usage_lines: list[str] = []
    subcommands: dict[str, str] = {}
    options: set[str] = set()
    section: str | None = None

    for raw_line in text.splitlines():
        line = raw_line.rstrip()
        stripped = line.strip()

        if not stripped:
            if section in ("commands", "options"):
                section = None
            continue

        if stripped.startswith("Usage:"):
            usage_lines.append(stripped)
            for opt in _OPTION_RE.findall(stripped):
                options.add(opt)
            section = "usage"
            continue

        lower = stripped.lower()
        if lower in ("commands:", "subcommands:"):
            section = "commands"
            continue
        if lower in ("options:", "flags:"):
            section = "options"
            continue
        if lower in ("arguments:", "args:"):
            section = "arguments"
            continue

        # Handle non-clap usage lines such as orbist-mobile's first line.
        if section is None and not usage_lines and stripped.startswith("orbist"):
            usage_lines.append(stripped)
            for opt in _OPTION_RE.findall(stripped):
                options.add(opt)
            continue

        if section == "commands":
            # Stop if an unindented non-command line appears.
            if not raw_line.startswith((" ", "\t")):
                section = None
                continue
            parts = stripped.split(None, 1)
            if not parts:
                continue
            cmd_name = parts[0]
            cmd_desc = parts[1].strip() if len(parts) > 1 else ""
            # Skip interactive pseudo-commands like "help / quit" or "help".
            if cmd_name in ("help", "quit") or "/" in cmd_name:
                continue
            if re.match(r"^[a-zA-Z0-9][a-zA-Z0-9_-]*$", cmd_name):
                subcommands[cmd_name] = cmd_desc
            continue

        if section == "options":
            if not raw_line.startswith((" ", "\t")):
                section = None
                continue
            for opt in _OPTION_RE.findall(stripped):
                options.add(opt)
            for short_opt in _SHORT_OPTION_RE.findall(stripped):
                options.add(short_opt)
            continue

        # Collect any inline --flags mentioned in description/usage lines.
        if section is None and stripped.startswith("--"):
            for opt in _OPTION_RE.findall(stripped):
                options.add(opt)

    return {
        "usage": "\n".join(usage_lines),
        "subcommands": subcommands,
        "options": sorted(options),
    }


def _run_help(
    cmd: list[str],
    timeout: int = 10,
    runner: Any = None,
) -> tuple[int, str, str]:
    """Execute `<cmd> --help` and return (returncode, stdout, stderr)."""
    if runner is not None:
        return runner(cmd, timeout)
    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
        return proc.returncode, proc.stdout, proc.stderr
    except (OSError, subprocess.TimeoutExpired) as exc:
        return 127, "", str(exc)


def discover_binary(
    binary_name: str,
    binary_path: Path | None,
    *,
    prefix: tuple[str, ...] = (),
    max_depth: int = 3,
    timeout: int = 10,
    runner: Any = None,
) -> dict[str, Any]:
    """Recursively discover subcommands and options from a binary's `--help`."""
    if binary_path is None or (runner is None and not binary_path.is_file()):
        return {
            "binary": binary_name,
            "path": str(binary_path) if binary_path else None,
            "available": False,
            "error": "binary not found",
            "usage": "",
            "options": [],
            "subcommands": {},
        }

    def _walk(prefix: list[str], depth: int) -> dict[str, Any]:
        rc, out, err = _run_help([str(binary_path), *prefix, "--help"], timeout, runner)
        combined = out if out.strip() else err
        parsed = parse_help_output(combined)
        node: dict[str, Any] = {
            "available": rc == 0 or bool(parsed["usage"] or parsed["subcommands"]),
            "usage": parsed["usage"],
            "options": parsed["options"],
            "subcommands": {},
        }
        if depth < max_depth:
            # Only recurse into CLI subcommands if the usage indicates <COMMAND>
            # or clap-style subcommands (avoid invoking interactive REPL commands).
            is_cli_subcommand_help = (
                "<COMMAND>" in parsed["usage"]
                or "Commands:" in combined
                and "help / quit" not in combined
            )
            if is_cli_subcommand_help:
                for sub_name, sub_desc in parsed["subcommands"].items():
                    child = _walk([*prefix, sub_name], depth + 1)
                    child["description"] = sub_desc
                    node["subcommands"][sub_name] = child
            else:
                # Record interactive/REPL commands as leaf descriptors without executing them.
                for sub_name, sub_desc in parsed["subcommands"].items():
                    node["subcommands"][sub_name] = {
                        "available": True,
                        "interactive": True,
                        "description": sub_desc,
                        "usage": "",
                        "options": [],
                        "subcommands": {},
                    }
        return node

    root = _walk(list(prefix), 0)
    root["binary"] = binary_name
    root["path"] = str(binary_path)
    return root


def flatten_discovered_commands(
    binaries: dict[str, dict[str, Any]],
) -> dict[str, dict[str, Any]]:
    """Flatten nested binary trees into `'orbist-headless coordinator' -> {options, ...}`."""
    flat: dict[str, dict[str, Any]] = {}

    def _collect(prefix: str, node: dict[str, Any]) -> None:
        if not node.get("available"):
            return
        flat[prefix] = {
            "options": list(node.get("options", [])),
            "usage": node.get("usage", ""),
            "interactive": bool(node.get("interactive", False)),
        }
        for sub_name, sub_node in node.get("subcommands", {}).items():
            _collect(f"{prefix} {sub_name}", sub_node)

    for bin_name, bin_node in binaries.items():
        _collect(bin_name, bin_node)
    return flat


def parse_acceptance_map(acceptance_path: Path) -> dict[str, dict[str, Any]]:
    """Parse `docs/acceptance.md` into per-case readiness metadata."""
    cases: dict[str, dict[str, Any]] = {}
    if not acceptance_path.is_file():
        return cases

    root = acceptance_path.parent.parent
    headless_dirs = [
        (path.relative_to(root).as_posix() + "/" if path != root else "../src/")
        for path, manifest in workspace_packages(root)
        if manifest.get("package", {}).get("name") == "orbist-headless"
        or has_bin(manifest, "orbist-headless")
    ]
    text = acceptance_path.read_text(encoding="utf-8")
    for line in text.splitlines():
        match = _CASE_ROW_RE.match(line.strip())
        if not match:
            continue
        case_id, evidence_col, required_col = match.groups()
        links = [
            {"label": label, "target": target}
            for label, target in _MD_LINK_RE.findall(evidence_col)
        ]
        test_links = [
            lnk
            for lnk in links
            if "/tests/" in lnk["target"]
            or "tests.rs" in lnk["target"]
            or "test" in lnk["target"].lower()
            or "headless" in lnk["target"]
            or any(directory in lnk["target"] for directory in headless_dirs)
            or "fleet" in lnk["target"]
            or "sim" in lnk["target"]
        ]
        # Consider a case implemented when it has substantive evidence beyond a
        # single design/lib.rs placeholder row (e.g. multiple evidence links or
        # headless/fleet/sim/engine/desktop integration test references).
        has_substantive_tests = len(test_links) >= 2 or any(
            marker in evidence_col
            for marker in (
                *headless_dirs,
                "crates/fleet/",
                "crates/sim/",
                "crates/engine/tests/",
                "crates/net/tests/",
                "crates/cloud/tests/",
            )
        )
        cases[case_id] = {
            "case_id": case_id,
            "evidence_links": len(links),
            "test_links": len(test_links),
            "implemented": has_substantive_tests,
            "evidence_summary": evidence_col[:240],
            "required_verification": required_col[:240],
        }
    return cases


def locate_binaries(source_dir: Path, bin_dir: Path | None = None) -> dict[str, Path | None]:
    """Locate Orbist binaries in `bin_dir`, `target/release`, or `target/debug`."""
    candidates = [bin_dir] if bin_dir is not None else [
        source_dir / "target" / "release", source_dir / "target" / "debug"
    ]

    found: dict[str, Path | None] = {}
    for bin_name in CORE_BINARIES:
        resolved: Path | None = None
        for directory in candidates:
            candidate = directory / bin_name
            if candidate.is_file():
                resolved = candidate
                break
        found[bin_name] = resolved
    return found


def headless_command(installed: list[str]) -> list[str]:
    if any(Path(path).name == "orbist-headless" for path in installed):
        return ["orbist-headless"]
    return ["orbist", "--headless"]


def evaluate_readiness(
    source_dir: Path,
    *,
    bin_dir: Path | None = None,
    partial: bool = False,
    manifest_install: bool = False,
    runner: Any = None,
) -> dict[str, Any]:
    """Run full preflight discovery and evaluate the multi-device readiness gate."""
    acceptance_path = source_dir / "docs" / "acceptance.md"
    cases = parse_acceptance_map(acceptance_path)
    binary_paths = locate_binaries(source_dir, bin_dir)

    discovered_binaries: dict[str, dict[str, Any]] = {}
    for bin_name, bin_path in binary_paths.items():
        discovered_binaries[bin_name] = discover_binary(
            bin_name, bin_path, runner=runner
        )

    discovered_binaries["orbist --headless"] = discover_binary(
        "orbist --headless", binary_paths["orbist"], prefix=("--headless",), runner=runner
    )
    flat_commands = flatten_discovered_commands(discovered_binaries)
    installed = ["orbist"] if manifest_install else [
        name for name in CORE_BINARIES if name in flat_commands
    ]
    headless = " ".join(headless_command(installed))
    flat_commands.update(flatten_discovered_commands({"{headless}": discovered_binaries[headless]}))

    missing_cases: list[str] = []
    for case_id in REQUIRED_CASES:
        info = cases.get(case_id)
        if not info or not info.get("implemented"):
            missing_cases.append(case_id)

    missing_binaries: list[str] = [
        name
        for name in CORE_BINARIES
        if not discovered_binaries.get(name, {}).get("available")
    ]

    missing_core_subcommands: list[str] = [
        f"{headless} {sub}"
        for sub in REQUIRED_HEADLESS_SUBCOMMANDS
        if f"{headless} {sub}" not in flat_commands
    ]

    reasons: list[str] = []
    if not acceptance_path.is_file():
        reasons.append(f"missing {acceptance_path}")
    if missing_cases:
        reasons.append(
            "unimplemented required multi-device cases: " + ", ".join(missing_cases)
        )
    if headless not in flat_commands:
        reasons.append("missing orbist-headless or orbist --headless")
    if missing_core_subcommands:
        reasons.append(
            "missing core headless subcommands: " + ", ".join(missing_core_subcommands)
        )

    hard_ready = len(reasons) == 0
    if hard_ready:
        status = "ready"
        can_proceed = True
    elif partial:
        status = "partial"
        can_proceed = True
    else:
        status = "not_ready"
        can_proceed = False

    return {
        "source_dir": str(source_dir),
        "acceptance_map": str(acceptance_path),
        "status": status,
        "ready": hard_ready,
        "can_proceed": can_proceed,
        "partial": partial,
        "required_cases": list(REQUIRED_CASES),
        "missing_cases": missing_cases,
        "missing_binaries": missing_binaries,
        "missing_core_subcommands": missing_core_subcommands,
        "reasons": reasons,
        "cases": cases,
        "binaries": discovered_binaries,
        "commands": flat_commands,
    }
