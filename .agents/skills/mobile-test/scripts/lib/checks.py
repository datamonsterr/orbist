"""Deterministic fast layout, keyboard occlusion, semantics, and PNG checks.

Inspired by T3 Code's `scripts/mobile-e2e/checks.ts` and `scripts/mobile-audit/diff.ts`.
"""

from __future__ import annotations

from dataclasses import dataclass, asdict
from pathlib import Path
import struct
import zlib
from typing import Any, Sequence

from .driver import Rect, Snapshot, SnapshotNode

FORBIDDEN_ERROR_TAGS = ("card-error", "card-unsafe-data")
FORBIDDEN_TEXT_PATTERNS = (
    "has stopped",
    "keeps stopping",
    "isn't responding",
    "unhandled exception",
    "fatal error",
)


@dataclass(frozen=True)
class CheckResult:
    name: str
    passed: bool
    severity: str  # "high" | "medium" | "low"
    detail: str

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


def inspect_png(path: Path) -> dict[str, Any]:
    """Validate PNG header, dimensions, and verify image is not completely blank/black."""
    if not path.is_file():
        return {"valid": False, "reason": "file missing", "bytes": 0, "width": 0, "height": 0}
    raw = path.read_bytes()
    if len(raw) < 33 or not raw.startswith(b"\x89PNG\r\n\x1a\n"):
        return {"valid": False, "reason": "invalid PNG signature", "bytes": len(raw), "width": 0, "height": 0}
    if raw[12:16] != b"IHDR":
        return {"valid": False, "reason": "missing IHDR chunk", "bytes": len(raw), "width": 0, "height": 0}
    width, height = struct.unpack(">II", raw[16:24])
    # Collect IDAT payload to confirm non-degenerate image content
    idat_chunks: list[bytes] = []
    pos = 8
    while pos + 8 <= len(raw):
        length = struct.unpack(">I", raw[pos : pos + 4])[0]
        ctype = raw[pos + 4 : pos + 8]
        chunk_data = raw[pos + 8 : pos + 8 + length]
        if ctype == b"IDAT":
            idat_chunks.append(chunk_data)
        pos += 12 + length
    unique_bytes = 0
    if idat_chunks:
        try:
            # Sample first 16 KiB of decompressed scanlines to catch all-black / all-white captures
            decomp = zlib.decompressobj().decompress(b"".join(idat_chunks), 16384)
            unique_bytes = len(set(decomp))
        except zlib.error:
            return {"valid": False, "reason": "corrupt IDAT zlib stream", "bytes": len(raw), "width": width, "height": height}
    return {
        "valid": width > 0 and height > 0 and unique_bytes >= 4,
        "reason": "ok" if (width > 0 and height > 0 and unique_bytes >= 4) else f"blank/degenerate image (unique={unique_bytes})",
        "bytes": len(raw),
        "width": width,
        "height": height,
        "unique_sample_bytes": unique_bytes,
    }


def _inside_viewport(rect: Rect, vp: Rect, *, tolerance: int = 4) -> bool:
    if rect.width <= 0 or rect.height <= 0:
        return True
    return (
        rect.x >= vp.x - tolerance
        and rect.y >= vp.y - tolerance
        and rect.right <= vp.right + tolerance
        and rect.bottom <= vp.bottom + tolerance
    )


def _min_touch_px(snapshot: Snapshot) -> int:
    # 40dp minimum interactive hit target heuristic (density 160 = 1x on Android; ~3x logical on iOS)
    if snapshot.platform == "ios":
        return 36
    scale = max(1.0, snapshot.density / 160.0)
    return int(round(36 * scale))


def run_step_checks(
    snapshot: Snapshot,
    screenshot_path: Path | None = None,
    *,
    required_tags: Sequence[str] = (),
    required_texts: Sequence[str] = (),
    forbidden_tags: Sequence[str] = (),
    expect_keyboard_clear_tags: Sequence[str] = (),
    allow_join_problem: bool = False,
) -> list[CheckResult]:
    """Run fast deterministic assertions on a captured screen step."""
    results: list[CheckResult] = []
    vp = snapshot.viewport

    # 1. Screenshot validity
    if screenshot_path is not None:
        png = inspect_png(screenshot_path)
        results.append(
            CheckResult(
                name="screenshot_valid",
                passed=bool(png["valid"]),
                severity="high",
                detail=f"{png['width']}x{png['height']} ({png['bytes']} B) — {png['reason']}",
            )
        )

    # 2. No Android/iOS crash dialog or forbidden error banner
    crash_hits: list[str] = []
    for node in snapshot.nodes:
        low = f"{node.text} {node.content_desc}".lower()
        for pat in FORBIDDEN_TEXT_PATTERNS:
            if pat in low:
                crash_hits.append(f"{node.ref}:{pat}")
    results.append(
        CheckResult(
            name="no_crash_dialog",
            passed=len(crash_hits) == 0,
            severity="high",
            detail="clean" if not crash_hits else f"detected crash/error dialog: {', '.join(crash_hits[:5])}",
        )
    )

    err_tags = list(FORBIDDEN_ERROR_TAGS) + list(forbidden_tags)
    if not allow_join_problem:
        err_tags.append("join-problem")
    present_errs = [t for t in dict.fromkeys(err_tags) if snapshot.by_id(t) is not None]
    results.append(
        CheckResult(
            name="no_error_banners",
            passed=len(present_errs) == 0,
            severity="high",
            detail="none" if not present_errs else f"unexpected error tags visible: {', '.join(present_errs)}",
        )
    )

    # 3. Required tags & texts
    for tag in required_tags:
        node = snapshot.by_id(tag)
        results.append(
            CheckResult(
                name=f"tag_present:{tag}",
                passed=node is not None,
                severity="high",
                detail=f"found at {node.bounds.to_dict()}" if node else f"missing tag '{tag}'",
            )
        )
    for text in required_texts:
        node = snapshot.by_text(text)
        results.append(
            CheckResult(
                name=f"text_present:{text[:24]}",
                passed=node is not None,
                severity="high",
                detail=f"matched '{node.label[:48]}'" if node else f"missing text '{text}'",
            )
        )

    # 4. Tagged interactive controls remain within viewport bounds (no horizontal/vertical clipping)
    clipped: list[str] = []
    tiny_targets: list[str] = []
    min_px = _min_touch_px(snapshot)
    scroll_areas = [
        n.bounds
        for n in snapshot.nodes
        if "scroll" in n.class_name.lower() and n.bounds.width > 0 and n.bounds.height > 0
    ]
    for node in snapshot.nodes:
        if not node.short_id:
            continue
        if node.package and not node.package.startswith("dev.orbist."):
            continue
        if node.bounds.width <= 0 or node.bounds.height <= 0:
            continue
        if not _inside_viewport(node.bounds, vp):
            clipped.append(f"{node.short_id}({node.bounds.x},{node.bounds.y},{node.bounds.width}x{node.bounds.height})")
        scroll_clipped = (
            node.bounds.height < 24
            and node.bounds.width >= min_px
            and any(
                node.bounds.x >= sa.x - 4
                and node.bounds.right <= sa.right + 4
                and (abs(node.bounds.y - sa.y) <= 6 or abs(node.bounds.bottom - sa.bottom) <= 6)
                for sa in scroll_areas
            )
        )
        if node.clickable and not scroll_clipped and (node.bounds.width < min_px or node.bounds.height < min_px):
            tiny_targets.append(f"{node.short_id}({node.bounds.width}x{node.bounds.height}px<{min_px}px)")

    results.append(
        CheckResult(
            name="controls_within_viewport",
            passed=len(clipped) == 0,
            severity="medium",
            detail=f"all tagged controls inside {vp.width}x{vp.height}" if not clipped else f"clipped: {', '.join(clipped[:6])}",
        )
    )
    results.append(
        CheckResult(
            name="touch_target_size",
            passed=len(tiny_targets) == 0,
            severity="low",
            detail=f"all clickable tagged targets >= {min_px}px" if not tiny_targets else f"small targets: {', '.join(tiny_targets[:6])}",
        )
    )

    # 5. Keyboard occlusion check (critical for Orbist portrait/landscape narrow phone spec)
    if snapshot.keyboard is not None or expect_keyboard_clear_tags:
        kb = snapshot.keyboard
        occluded: list[str] = []
        if kb is not None:
            check_nodes: list[SnapshotNode] = []
            for tag in expect_keyboard_clear_tags:
                n = snapshot.by_id(tag)
                if n is not None:
                    check_nodes.append(n)
            for n in snapshot.nodes:
                if n.focused and n not in check_nodes:
                    check_nodes.append(n)
            for n in check_nodes:
                if n.bounds.bottom > kb.y + 4:
                    occluded.append(f"{n.short_id or n.ref}(bottom={n.bounds.bottom}>kb_top={kb.y})")
        results.append(
            CheckResult(
                name="keyboard_clear",
                passed=len(occluded) == 0,
                severity="high",
                detail=(
                    f"clear above keyboard y={kb.y}"
                    if kb and not occluded
                    else ("keyboard not open" if kb is None else f"occluded by keyboard: {', '.join(occluded)}")
                ),
            )
        )

    return results
