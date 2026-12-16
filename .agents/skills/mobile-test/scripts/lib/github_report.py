"""Bridge mobile-test runs into multidevice-test GitHub artifact publishing + issue filing."""

from __future__ import annotations

import importlib
import importlib.util
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from typing import Any

from . import config


def _load_multidevice_reporting() -> tuple[Any, Any, Any]:
    mdt_lib_dir = config.repo_root() / ".agents" / "skills" / "multidevice-test" / "scripts" / "lib"
    if not (mdt_lib_dir / "evidence.py").is_file():
        raise RuntimeError(f"multidevice-test reporting libs not found under {mdt_lib_dir}")
    pkg_name = "_mdt_lib"
    if pkg_name not in sys.modules:
        spec = importlib.util.spec_from_file_location(
            pkg_name,
            mdt_lib_dir / "__init__.py",
            submodule_search_locations=[str(mdt_lib_dir)],
        )
        if spec is None or spec.loader is None:
            raise RuntimeError(f"Unable to load package from {mdt_lib_dir}")
        pkg = importlib.util.module_from_spec(spec)
        sys.modules[pkg_name] = pkg
        spec.loader.exec_module(pkg)
    evidence = importlib.import_module(f"{pkg_name}.evidence")
    reporting = importlib.import_module(f"{pkg_name}.reporting")
    capture_metadata = importlib.import_module(f"{pkg_name}.capture_metadata")
    return evidence, reporting, capture_metadata


def _detect_repo() -> str:
    try:
        proc = subprocess.run(
            ["git", "remote", "get-url", "origin"],
            cwd=config.repo_root(),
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


def _current_branch() -> str:
    try:
        proc = subprocess.run(
            ["git", "rev-parse", "--abbrev-ref", "HEAD"],
            cwd=config.repo_root(),
            capture_output=True,
            text=True,
            check=False,
        )
        branch = proc.stdout.strip()
        if branch and branch != "HEAD":
            return branch
    except OSError:
        pass
    return "unknown"


def _round_id_from_manifest(manifest: dict[str, Any]) -> tuple[str, str]:
    started = str(manifest.get("started_at") or "").strip()
    m = re.match(r"^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})Z$", started)
    if m:
        y, mo, d, hh, mm, ss = m.groups()
        return f"{y}{mo}{d}T{hh}{mm}{ss}Z", f"{y}-{mo}-{d}"
    run_id = str(manifest.get("run_id") or "unknown").replace("-", "T", 1)
    date_part = run_id[:8]
    date_iso = f"{date_part[:4]}-{date_part[4:6]}-{date_part[6:8]}" if len(date_part) == 8 and date_part.isdigit() else "unknown-date"
    return run_id, date_iso


def _is_scroll_clipped_finding(run_dir: Path, step_snap_rel: str | None, detail: str) -> bool:
    """Filter legacy false positives where a button was clipped to <24px at a scroll-area edge."""
    if not step_snap_rel or "px<" not in detail:
        return False
    m = re.match(r"^small targets:\s*([A-Za-z0-9_-]+)\((\d+)x(\d+)px<(\d+)px\)$", detail.strip())
    if not m:
        return False
    tag, w_s, h_s, min_s = m.groups()
    if int(h_s) >= 24 or int(w_s) < int(min_s):
        return False
    snap_file = run_dir / step_snap_rel
    if not snap_file.is_file():
        return False
    try:
        snap = json.loads(snap_file.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return False
    nodes = snap.get("nodes") or []
    target = next((n for n in nodes if n.get("short_id") == tag), None)
    if not target:
        return False
    tb = target.get("bounds") or {}
    tx, ty, tw, th = int(tb.get("x", 0)), int(tb.get("y", 0)), int(tb.get("width", 0)), int(tb.get("height", 0))
    for n in nodes:
        if "scroll" not in str(n.get("class_name", "")).lower():
            continue
        sb = n.get("bounds") or {}
        sx, sy, sw, sh = int(sb.get("x", 0)), int(sb.get("y", 0)), int(sb.get("width", 0)), int(sb.get("height", 0))
        if sw <= 0 or sh <= 0:
            continue
        if tx >= sx - 4 and tx + tw <= sx + sw + 4 and (abs(ty - sy) <= 6 or abs((ty + th) - (sy + sh)) <= 6):
            return True
    return False


def build_round_bundle(
    run_dir: Path,
    stage_dir: Path,
    *,
    branch: str | None = None,
    pr_number: int | None = None,
    include_low_checks: bool = True,
    mark_window: Any = None,
) -> dict[str, Any]:
    """Convert a mobile-test run directory into a multidevice-test `round.json` + `evidence/` tree."""
    manifest_path = run_dir / "manifest.json"
    if not manifest_path.is_file():
        raise FileNotFoundError(f"Missing manifest.json in {run_dir}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    round_id, date_iso = _round_id_from_manifest(manifest)
    dev = manifest.get("device") or {}
    platform = str(dev.get("platform") or "android")
    dev_label = f"{dev.get('manufacturer', '')} {dev.get('model', dev.get('serial', 'phone'))}".strip()
    transport = str(dev.get("transport") or "usb")

    evidence_dir = stage_dir / "evidence"
    evidence_dir.mkdir(parents=True, exist_ok=True)

    mdt_journeys: list[dict[str, Any]] = []
    findings: list[dict[str, Any]] = []

    for j in manifest.get("journeys", []):
        jid = str(j["id"])
        spec_cases = list(j.get("spec_cases") or ["I07"])
        primary_case = spec_cases[0]
        j_steps: list[dict[str, Any]] = []
        j_evidence_refs: list[str] = []

        for step in j.get("steps", []):
            step_id = str(step["name"])
            step_ev_dir = evidence_dir / jid / step_id
            step_ev_dir.mkdir(parents=True, exist_ok=True)
            step_artifacts: list[str] = []

            shot_rel = step.get("screenshot")
            if shot_rel and (run_dir / shot_rel).is_file():
                dst = step_ev_dir / Path(shot_rel).name
                shutil.copy2(run_dir / shot_rel, dst)
                if mark_window is not None:
                    mark_window(dst)
                rel_ref = str(dst.relative_to(stage_dir))
                step_artifacts.append(rel_ref)
                j_evidence_refs.append(rel_ref)

            snap_rel = step.get("snapshot")
            if snap_rel and (run_dir / snap_rel).is_file():
                dst_snap = step_ev_dir / Path(snap_rel).name
                shutil.copy2(run_dir / snap_rel, dst_snap)
                step_artifacts.append(str(dst_snap.relative_to(stage_dir)))

            failed_high = [
                c for c in step.get("checks", []) if not c.get("passed") and c.get("severity") == "high"
            ]
            step_status = "fail" if failed_high or (j.get("status") == "fail" and step_id == "failure-state") else "pass"
            step_reason = (
                "; ".join(f"{c['name']}: {c['detail']}" for c in failed_high)
                if failed_high
                else (str(j.get("error") or "failed") if step_status == "fail" else "ok")
            )
            j_steps.append(
                {
                    "step_id": step_id,
                    "host": "phone",
                    "action": "mobile-test",
                    "status": step_status,
                    "reason": step_reason,
                    "elapsed_seconds": round(float(step.get("duration_ms", 0)) / 1000.0, 2),
                    "input": {
                        "journey_id": jid,
                        "step_id": step_id,
                        "host": "phone",
                        "os": f"{platform} {dev.get('android_release', dev.get('os_version', ''))}".strip(),
                        "timestamp": step.get("captured_at"),
                        "orientation": step.get("orientation"),
                    },
                    "artifacts": step_artifacts,
                }
            )

            if include_low_checks:
                for chk in step.get("checks", []):
                    if chk.get("passed"):
                        continue
                    if chk.get("severity") == "high" and j.get("status") == "fail":
                        continue
                    detail = str(chk.get("detail") or "")
                    if chk.get("name") == "touch_target_size" and _is_scroll_clipped_finding(run_dir, snap_rel, detail):
                        continue
                    findings.append(
                        {
                            "kind": "ux",
                            "case": primary_case,
                            "journey_id": jid,
                            "step_id": step_id,
                            "tier": "real",
                            "severity": str(chk.get("severity") or "low"),
                            "failure_class": "product",
                            "title": f"Mobile {chk['name']} on {jid} ({step_id})",
                            "root_cause": f"{chk['name']} failed on {dev_label} ({platform}): {detail}",
                            "proposed_fix": f"Ensure controls in `{jid}` ({step_id}) satisfy mobile `{chk['name']}` sizing/bounds.",
                            "evidence_refs": [r for r in step_artifacts if r.endswith(".png")] or step_artifacts[:1],
                        }
                    )

        failure_log = run_dir / "logs" / f"{jid}-failure.log"
        if failure_log.is_file():
            log_dir = evidence_dir / jid / "logs"
            log_dir.mkdir(parents=True, exist_ok=True)
            dst_log = log_dir / failure_log.name
            shutil.copy2(failure_log, dst_log)
            j_evidence_refs.append(str(dst_log.relative_to(stage_dir)))

        j_status = str(j.get("status") or "fail")
        if j_status != "pass":
            findings.append(
                {
                    "kind": "bug",
                    "case": primary_case,
                    "journey_id": jid,
                    "step_id": j_steps[-1]["step_id"] if j_steps else jid,
                    "tier": "real",
                    "severity": "high",
                    "failure_class": "product",
                    "title": f"{jid} failed on {platform} ({j.get('title', jid)})",
                    "root_cause": str(j.get("error") or "Mobile journey failed"),
                    "proposed_fix": f"Inspect captured screenshot/logcat for {jid} and fix the mobile regression.",
                    "evidence_refs": j_evidence_refs[-2:] if j_evidence_refs else [],
                }
            )

        mdt_journeys.append(
            {
                "id": jid,
                "title": j.get("title", jid),
                "case": primary_case,
                "tier": "real",
                "coordinator": "phone",
                "status": "pass" if j_status == "pass" else "fail",
                "duration_s": j.get("duration_s", 0),
                "note": j.get("note", ""),
                "steps": j_steps,
            }
        )

    all_passed = all(j["status"] == "pass" for j in mdt_journeys)
    round_data: dict[str, Any] = {
        "round_id": round_id,
        "date": date_iso,
        "sha": str(manifest.get("git_sha") or config.git_head_sha()),
        "branch": branch or _current_branch(),
        "tier": "real",
        "partial": True,
        "coordinator": f"phone ({dev_label} via {transport})",
        "overall_result": "pass" if all_passed else "fail",
        "canaries": [],
        "journeys": mdt_journeys,
        "findings": findings,
    }
    if pr_number is not None:
        round_data["pr_number"] = pr_number
    (stage_dir / "round.json").write_text(json.dumps(round_data, indent=2), encoding="utf-8")
    return round_data


def publish_and_report(
    run_dir: Path,
    *,
    repo: str | None = None,
    file_issues: bool = True,
    dry_run: bool = False,
    remove_local: bool = False,
    pr_number: int | None = None,
    include_low_checks: bool = True,
) -> dict[str, Any]:
    """Publish sanitized mobile-test artifacts to `mdt-evidence` and file GitHub sub-issues."""
    evidence, reporting, capture_metadata = _load_multidevice_reporting()
    target_repo = repo or _detect_repo()
    resolved_run = run_dir.resolve()

    with tempfile.TemporaryDirectory(prefix="orbist-mobile-report-") as tmp:
        stage_dir = Path(tmp)
        round_data = build_round_bundle(
            resolved_run,
            stage_dir,
            pr_number=pr_number,
            include_low_checks=include_low_checks,
            mark_window=capture_metadata.mark_window,
        )
        if dry_run:
            evidence.prepare_artifacts(round_data, stage_dir, target_repo)
            plan = reporting.build_report_plan(round_data, repo=target_repo, existing_open_issues=[])
            return {
                "dry_run": True,
                "repo": target_repo,
                "round_id": round_data["round_id"],
                "findings_count": len(round_data["findings"]),
                "plan": plan,
                "local_removed": False,
            }

        evidence.publish(round_data, stage_dir, target_repo)
        report_res: dict[str, Any] = {}
        if file_issues:
            report_res = reporting.execute_report_plan(round_data, repo=target_repo)

    removed = False
    if remove_local and resolved_run.is_dir():
        shutil.rmtree(resolved_run)
        removed = True

    return {
        "dry_run": False,
        "repo": target_repo,
        "round_id": round_data["round_id"],
        "evidence_branch": evidence.BRANCH,
        "findings_count": len(round_data["findings"]),
        "report": report_res,
        "local_removed": removed,
        "removed_dir": str(resolved_run) if removed else None,
    }


def remove_local_runs(runs_root: Path | None = None, *, keep_latest: bool = False) -> list[str]:
    """Delete local saved run directories under `.agents/skills/mobile-test/state/runs/`."""
    root = (runs_root or config.runs_dir()).resolve()
    if not root.is_dir():
        return []
    dirs = sorted((p for p in root.iterdir() if p.is_dir()), reverse=True)
    targets = dirs[1:] if keep_latest and dirs else dirs
    removed: list[str] = []
    for d in targets:
        shutil.rmtree(d)
        removed.append(str(d))
    return removed
