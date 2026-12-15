"""Screenshot observer, HTML visual gallery, Markdown report, run diffing, and trace export.

Saves every step's PNG + normalized snapshot JSON + UI XML under:
  .agents/skills/mobile-test/state/runs/<timestamp>/
and builds:
  - manifest.json  (machine-readable run summary)
  - report.md      (terse findings + links + optional vision-review prompt)
  - index.html     (self-contained gallery with interactive bounding-box overlays)
"""

from __future__ import annotations

import hashlib
import html
import json
from pathlib import Path
from typing import Any

from . import config


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()[:16]


def summarize_manifest(manifest: dict[str, Any]) -> dict[str, Any]:
    journeys = manifest.get("journeys", [])
    total_steps = sum(len(j.get("steps", [])) for j in journeys)
    failed_journeys = [j["id"] for j in journeys if j.get("status") == "fail"]
    skipped_journeys = [j["id"] for j in journeys if j.get("status") == "skip"]
    failed_checks: list[dict[str, Any]] = []
    for j in journeys:
        for step in j.get("steps", []):
            for chk in step.get("checks", []):
                if not chk.get("passed"):
                    failed_checks.append(
                        {
                            "journey": j["id"],
                            "step": step["name"],
                            "check": chk["name"],
                            "severity": chk.get("severity", "medium"),
                            "detail": chk.get("detail", ""),
                            "screenshot": step.get("screenshot"),
                        }
                    )
    high_fails = [c for c in failed_checks if c["severity"] == "high"]
    return {
        "journeys_total": len(journeys),
        "journeys_passed": len([j for j in journeys if j.get("status") == "pass"]),
        "journeys_failed": len(failed_journeys),
        "journeys_skipped": len(skipped_journeys),
        "steps_total": total_steps,
        "failed_checks_total": len(failed_checks),
        "high_severity_failures": len(high_fails),
        "failed_journeys": failed_journeys,
        "failed_checks": failed_checks,
    }


def render_markdown_report(run_dir: Path, manifest: dict[str, Any]) -> str:
    summary = summarize_manifest(manifest)
    dev = manifest.get("device", {})
    lines: list[str] = [
        f"# Orbist Mobile Test Report — {manifest.get('run_id', run_dir.name)}",
        "",
        f"- **Timestamp**: `{manifest.get('started_at', '')}` → `{manifest.get('finished_at', '')}` ({manifest.get('duration_s', 0):.1f}s)",
        f"- **Git SHA**: `{manifest.get('git_sha', 'unknown')}` | **APK**: `{manifest.get('apk_source', 'n/a')}` (`{manifest.get('apk_fingerprint', 'n/a')}`)",
        f"- **Device**: `{dev.get('manufacturer', '')} {dev.get('model', dev.get('serial', 'unknown'))}` (`{dev.get('platform', 'unknown')}` via `{dev.get('backend', '?')}` / `{dev.get('transport', '?')}`, OS `{dev.get('android_release', dev.get('mode', '?'))}`)",
        f"- **Result**: **{summary['journeys_passed']}/{summary['journeys_total']} journeys passed**, {summary['steps_total']} screenshots captured, {summary['failed_checks_total']} check finding(s) ({summary['high_severity_failures']} high)",
        f"- **Visual Gallery**: `{run_dir / 'index.html'}`",
        "",
        "## Journeys",
        "",
        "| Journey | Spec | Status | Duration | Steps | Notes |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for j in manifest.get("journeys", []):
        icon = {"pass": "PASS", "fail": "FAIL", "skip": "SKIP", "manual": "MANUAL"}.get(j.get("status", ""), j.get("status", ""))
        specs = ", ".join(j.get("spec_cases", []))
        note = (j.get("error") or j.get("note") or "").replace("\n", " ")[:120]
        lines.append(
            f"| `{j['id']}` {j.get('title', '')} | {specs} | **{icon}** | {j.get('duration_s', 0):.1f}s | {len(j.get('steps', []))} | {note} |"
        )

    if summary["failed_checks"]:
        lines += [
            "",
            "## Check Findings",
            "",
            "| Severity | Journey | Step | Check | Detail | Screenshot |",
            "| --- | --- | --- | --- | --- | --- |",
        ]
        for fc in summary["failed_checks"]:
            shot = f"`{fc['screenshot']}`" if fc.get("screenshot") else "-"
            lines.append(
                f"| **{fc['severity']}** | `{fc['journey']}` | `{fc['step']}` | `{fc['check']}` | {fc['detail']} | {shot} |"
            )

    lines += [
        "",
        "## Captured Screenshots (for visual review)",
        "",
    ]
    for j in manifest.get("journeys", []):
        for step in j.get("steps", []):
            shot = step.get("screenshot")
            if shot:
                abs_shot = (run_dir / shot).resolve()
                orient = step.get("orientation", "?")
                checks_ok = all(c.get("passed") for c in step.get("checks", []))
                badge = "ok" if checks_ok else "WARN"
                lines.append(f"- `[{j['id']}] {step['name']}` ({orient}, {badge}): `{abs_shot}`")

    return "\n".join(lines) + "\n"


def render_html_gallery(run_dir: Path, manifest: dict[str, Any]) -> str:
    """Self-contained HTML visual gallery with interactive bounding-box overlays and keyboard indicator."""
    summary = summarize_manifest(manifest)
    dev = manifest.get("device", {})
    cards_html: list[str] = []
    step_payloads: dict[str, Any] = {}

    for j in manifest.get("journeys", []):
        for step in j.get("steps", []):
            sid = f"{j['id']}__{step['name']}"
            shot_rel = step.get("screenshot") or ""
            snap_rel = step.get("snapshot") or ""
            snap_data: dict[str, Any] = {}
            if snap_rel and (run_dir / snap_rel).is_file():
                try:
                    snap_data = json.loads((run_dir / snap_rel).read_text(encoding="utf-8"))
                except json.JSONDecodeError:
                    snap_data = {}
            step_payloads[sid] = snap_data
            checks = step.get("checks", [])
            has_high_fail = any((not c.get("passed")) and c.get("severity") == "high" for c in checks)
            has_warn = any(not c.get("passed") for c in checks)
            status_cls = "fail" if has_high_fail else ("warn" if has_warn else "pass")
            checks_li = "".join(
                f"<li class='{'ok' if c.get('passed') else c.get('severity', 'medium')}'>"
                f"<strong>{html.escape(c.get('name', ''))}</strong>: {html.escape(c.get('detail', ''))}</li>"
                for c in checks
            )
            img_block = (
                f"<div class='shot-wrap' data-step='{html.escape(sid)}'>"
                f"<img src='{html.escape(shot_rel)}' alt='{html.escape(sid)}' loading='lazy' />"
                f"<canvas class='overlay'></canvas></div>"
                if shot_rel
                else "<div class='no-shot'>No screenshot</div>"
            )
            cards_html.append(
                f"<article class='card {status_cls}' data-status='{status_cls}' data-journey='{html.escape(j['id'])}'>"
                f"<header><span class='badge {status_cls}'>{status_cls.upper()}</span> "
                f"<code>{html.escape(j['id'])}</code> · {html.escape(step['name'])} "
                f"<span class='meta'>{html.escape(step.get('orientation', ''))} · {step.get('duration_ms', 0)}ms</span></header>"
                f"{img_block}"
                f"<ul class='checks'>{checks_li}</ul>"
                f"</article>"
            )

    payload_json = json.dumps(step_payloads).replace("</", "<\\/")
    title = f"Orbist Mobile Test — {manifest.get('run_id', run_dir.name)}"
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<title>{html.escape(title)}</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; margin: 0; background: #0f1115; color: #e6e8ec; }}
  .top {{ padding: 16px 24px; background: #161a22; border-bottom: 1px solid #262c38; display: flex; flex-wrap: wrap; gap: 16px; align-items: center; justify-content: space-between; }}
  .top h1 {{ margin: 0; font-size: 18px; }}
  .stats {{ font-size: 13px; color: #aab2c0; }}
  .controls {{ display: flex; gap: 10px; align-items: center; }}
  button, label {{ font-size: 13px; background: #222836; color: #e6e8ec; border: 1px solid #353e52; border-radius: 6px; padding: 6px 10px; cursor: pointer; }}
  button.active {{ background: #2f5bea; border-color: #4f78ff; }}
  .grid {{ display: grid; grid-template-columns: repeat(auto-fill, minmax(340px, 1fr)); gap: 16px; padding: 20px; }}
  .card {{ background: #161a22; border: 1px solid #262c38; border-radius: 10px; overflow: hidden; display: flex; flex-direction: column; }}
  .card.fail {{ border-color: #d94c4c; }}
  .card.warn {{ border-color: #d99b26; }}
  .card header {{ padding: 10px 12px; font-size: 13px; border-bottom: 1px solid #232936; display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }}
  .meta {{ margin-left: auto; color: #8c95a6; font-size: 11px; }}
  .badge {{ font-size: 10px; font-weight: 700; padding: 2px 6px; border-radius: 4px; }}
  .badge.pass {{ background: #194d33; color: #7ae2a6; }}
  .badge.warn {{ background: #594112; color: #f6c453; }}
  .badge.fail {{ background: #5e1b1b; color: #ff8f8f; }}
  .shot-wrap {{ position: relative; background: #0a0c10; display: flex; justify-content: center; }}
  .shot-wrap img {{ width: 100%; height: auto; display: block; max-height: 540px; object-fit: contain; }}
  .shot-wrap canvas.overlay {{ position: absolute; inset: 0; width: 100%; height: 100%; pointer-events: none; }}
  .checks {{ list-style: none; margin: 0; padding: 10px 12px; font-size: 12px; display: flex; flex-direction: column; gap: 4px; }}
  .checks li.ok {{ color: #8ad6a6; }}
  .checks li.low {{ color: #e6c675; }}
  .checks li.medium {{ color: #f4a261; }}
  .checks li.high {{ color: #ff7b7b; }}
</style>
</head>
<body>
<div class="top">
  <div>
    <h1>{html.escape(title)}</h1>
    <div class="stats">
      Device: {html.escape(str(dev.get('manufacturer', '')))} {html.escape(str(dev.get('model', dev.get('serial', 'unknown'))))}
      ({html.escape(str(dev.get('platform', '?')))} / {html.escape(str(dev.get('backend', '?')))}) ·
      Journeys: {summary['journeys_passed']}/{summary['journeys_total']} passed ·
      Steps: {summary['steps_total']} · Findings: {summary['failed_checks_total']}
    </div>
  </div>
  <div class="controls">
    <button class="active" onclick="filterCards('all', this)">All</button>
    <button onclick="filterCards('fail', this)">Failures</button>
    <button onclick="filterCards('warn', this)">Warnings</button>
    <label><input type="checkbox" id="toggleBoxes" checked onchange="drawAll()" /> Show UI bounds &amp; keyboard</label>
  </div>
</div>
<main class="grid">
  {''.join(cards_html)}
</main>
<script>
const SNAPSHOTS = {payload_json};
function filterCards(kind, btn) {{
  document.querySelectorAll('.controls button').forEach(b => b.classList.remove('active'));
  btn.classList.add('active');
  document.querySelectorAll('.card').forEach(c => {{
    const st = c.dataset.status;
    c.style.display = (kind === 'all' || st === kind || (kind === 'warn' && (st === 'warn' || st === 'fail'))) ? '' : 'none';
  }});
}}
function drawOverlay(wrap) {{
  const img = wrap.querySelector('img');
  const canvas = wrap.querySelector('canvas');
  if (!img || !canvas || !img.naturalWidth) return;
  const rect = img.getBoundingClientRect();
  canvas.width = rect.width;
  canvas.height = rect.height;
  const ctx = canvas.getContext('2d');
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  if (!document.getElementById('toggleBoxes').checked) return;
  const snap = SNAPSHOTS[wrap.dataset.step];
  if (!snap || !snap.viewport) return;
  // Map viewport coords into contained image box
  const scale = Math.min(rect.width / img.naturalWidth, rect.height / img.naturalHeight);
  const drawW = img.naturalWidth * scale;
  const drawH = img.naturalHeight * scale;
  const offX = (rect.width - drawW) / 2;
  const offY = (rect.height - drawH) / 2;
  const sx = drawW / (snap.viewport.width || img.naturalWidth);
  const sy = drawH / (snap.viewport.height || img.naturalHeight);
  if (snap.keyboard) {{
    const k = snap.keyboard;
    ctx.fillStyle = 'rgba(255, 99, 71, 0.22)';
    ctx.strokeStyle = 'rgba(255, 99, 71, 0.85)';
    ctx.lineWidth = 2;
    ctx.fillRect(offX + k.x * sx, offY + k.y * sy, k.width * sx, k.height * sy);
    ctx.strokeRect(offX + k.x * sx, offY + k.y * sy, k.width * sx, k.height * sy);
  }}
  (snap.nodes || []).forEach(n => {{
    if (!n.short_id || !n.bounds || n.bounds.width <= 0) return;
    const b = n.bounds;
    ctx.strokeStyle = n.focused ? '#38bdf8' : 'rgba(74, 222, 128, 0.7)';
    ctx.lineWidth = n.focused ? 2 : 1;
    ctx.strokeRect(offX + b.x * sx, offY + b.y * sy, b.width * sx, b.height * sy);
  }});
}}
function drawAll() {{ document.querySelectorAll('.shot-wrap').forEach(drawOverlay); }}
window.addEventListener('resize', drawAll);
document.querySelectorAll('.shot-wrap img').forEach(img => {{
  if (img.complete) drawOverlay(img.parentElement);
  else img.addEventListener('load', () => drawOverlay(img.parentElement));
}});
</script>
</body>
</html>
"""


def write_run_reports(run_dir: Path, manifest: dict[str, Any]) -> dict[str, Path]:
    run_dir.mkdir(parents=True, exist_ok=True)
    manifest_path = run_dir / "manifest.json"
    report_path = run_dir / "report.md"
    gallery_path = run_dir / "index.html"
    manifest["summary"] = summarize_manifest(manifest)
    manifest_path.write_text(json.dumps(manifest, indent=2, sort_keys=True), encoding="utf-8")
    report_path.write_text(render_markdown_report(run_dir, manifest), encoding="utf-8")
    gallery_path.write_text(render_html_gallery(run_dir, manifest), encoding="utf-8")
    return {"manifest": manifest_path, "report": report_path, "gallery": gallery_path}


def compare_runs(before_dir: Path, after_dir: Path) -> dict[str, Any]:
    """Compare two run directories for regressions in checks, missing tags, or changed screenshots."""
    before = json.loads((before_dir / "manifest.json").read_text(encoding="utf-8"))
    after = json.loads((after_dir / "manifest.json").read_text(encoding="utf-8"))

    def _index(m: dict[str, Any]) -> dict[str, dict[str, Any]]:
        out: dict[str, dict[str, Any]] = {}
        for j in m.get("journeys", []):
            for s in j.get("steps", []):
                out[f"{j['id']}:{s['name']}"] = s
        return out

    b_steps = _index(before)
    a_steps = _index(after)
    regressions: list[dict[str, Any]] = []
    visual_changes: list[dict[str, Any]] = []

    for key, a_step in a_steps.items():
        b_step = b_steps.get(key)
        b_checks = {c["name"]: c["passed"] for c in (b_step or {}).get("checks", [])}
        for chk in a_step.get("checks", []):
            if not chk["passed"] and b_checks.get(chk["name"], True):
                regressions.append({"step": key, "check": chk["name"], "severity": chk["severity"], "detail": chk["detail"]})
        if b_step and b_step.get("screenshot_sha256") and a_step.get("screenshot_sha256"):
            if b_step["screenshot_sha256"] != a_step["screenshot_sha256"]:
                visual_changes.append(
                    {
                        "step": key,
                        "before": str((before_dir / b_step["screenshot"]).resolve()),
                        "after": str((after_dir / a_step["screenshot"]).resolve()),
                    }
                )

    return {
        "before": str(before_dir),
        "after": str(after_dir),
        "regressions": regressions,
        "visual_changes": visual_changes,
        "has_regressions": len(regressions) > 0,
    }


def export_platform_trace_stub(out_root: Path, *, platform: str, case_id: str, trace: dict[str, Any]) -> Path:
    """Write a scrubbed platform drill trace JSON compatible with `crates/engine/tests/platform_drills.rs`."""
    payload = {"case": case_id, "platform": platform, **trace}
    dest = out_root / case_id / f"{platform}.json"
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return dest
