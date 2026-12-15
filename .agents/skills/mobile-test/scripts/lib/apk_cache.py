"""Fingerprint-cached Android APK builder and CI fallback (inspired by Orca & T3 Code)."""

from __future__ import annotations

import hashlib
import json
import shutil
from pathlib import Path
from typing import Any

from . import config

FINGERPRINT_INPUTS: tuple[str, ...] = (
    "android/build.gradle.kts",
    "android/settings.gradle.kts",
    "android/gradle.properties",
    "android/gradle/libs.versions.toml",
    "android/app/build.gradle.kts",
    "android/app/src/main",
    "android/kit/build.gradle.kts",
    "android/kit/src/main",
    "android/tailscale/go.mod",
    "android/tailscale/go.sum",
    "scripts/build-android-tailscale.sh",
    "src/shared/i18n/messages",
)


def compute_android_fingerprint(root: Path | None = None) -> str:
    """Compute deterministic SHA-256 fingerprint over Android build inputs."""
    base = (root or config.repo_root()).resolve()
    h = hashlib.sha256()
    for rel in sorted(FINGERPRINT_INPUTS):
        target = base / rel
        if not target.exists():
            continue
        if target.is_file():
            _hash_file(h, base, target)
        elif target.is_dir():
            for path in sorted(target.rglob("*")):
                if path.is_file() and "/build/" not in f"/{path.relative_to(base).as_posix()}/":
                    _hash_file(h, base, path)
    # Include android/tailscale Go sources (excluding build/)
    ts_dir = base / "android" / "tailscale"
    if ts_dir.is_dir():
        for path in sorted(ts_dir.rglob("*.go")):
            if "/build/" not in f"/{path.relative_to(base).as_posix()}/":
                _hash_file(h, base, path)
    return h.hexdigest()[:16]


def _hash_file(hasher: hashlib._Hash, root: Path, path: Path) -> None:
    rel = path.relative_to(root).as_posix().encode("utf-8")
    hasher.update(rel + b"\0")
    hasher.update(path.read_bytes())
    hasher.update(b"\0")


def prune_cache(cache_root: Path, keep: int = 3) -> None:
    if not cache_root.is_dir():
        return
    entries = sorted(
        (p for p in cache_root.iterdir() if p.is_dir()),
        key=lambda p: p.stat().st_mtime,
        reverse=True,
    )
    for stale in entries[keep:]:
        shutil.rmtree(stale, ignore_errors=True)


def ensure_debug_apk(
    *,
    root: Path | None = None,
    explicit_apk: Path | None = None,
    rebuild: bool = False,
    from_ci: bool = False,
    timeout: int = 1800,
) -> dict[str, Any]:
    """Return a ready debug APK path using fingerprint cache, explicit path, CI download, or Gradle build."""
    base = (root or config.repo_root()).resolve()
    if explicit_apk is not None:
        resolved = explicit_apk.expanduser().resolve()
        if not resolved.is_file():
            raise FileNotFoundError(f"Explicit APK not found: {resolved}")
        return {"apk": resolved, "source": "explicit", "fingerprint": "explicit", "cache_hit": True}

    fp = compute_android_fingerprint(base)
    cache_root = config.apk_cache_dir()
    cached_dir = cache_root / fp
    cached_apk = cached_dir / "app-debug.apk"

    if cached_apk.is_file() and not rebuild:
        cached_dir.touch()
        return {"apk": cached_apk, "source": "cache", "fingerprint": fp, "cache_hit": True}

    if from_ci:
        apk = _download_ci_apk(base, cached_dir)
        prune_cache(cache_root)
        return {"apk": apk, "source": "ci", "fingerprint": fp, "cache_hit": False}

    env = config.android_build_env()
    if "JAVA_HOME" not in env:
        raise RuntimeError("JAVA_HOME not found. Run `mise install java@temurin-21` or set JAVA_HOME.")
    if "ANDROID_HOME" not in env:
        raise RuntimeError("ANDROID_HOME not found. Run `.agents/skills/mobile-test/scripts/doctor`.")

    config.log(f"APK cache miss ({fp}); building debug APK with Gradle...")
    res = config.run_cmd(
        ["./gradlew", "--no-daemon", ":app:assembleDebug"],
        cwd=base / "android",
        env=env,
        timeout=timeout,
    )
    if res["exit_code"] != 0:
        tail = (res["stderr"] or res["stdout"])[-2000:]
        raise RuntimeError(f"Gradle :app:assembleDebug failed (exit {res['exit_code']}):\n{tail}")

    built_apk = base / "android" / "app" / "build" / "outputs" / "apk" / "debug" / "app-debug.apk"
    if not built_apk.is_file():
        raise FileNotFoundError(f"Expected built APK at {built_apk}")

    cached_dir.mkdir(parents=True, exist_ok=True)
    shutil.copy2(built_apk, cached_apk)
    (cached_dir / "meta.json").write_text(
        json.dumps({"fingerprint": fp, "built_at": config.utc_now(), "sha": config.git_head_sha(base)}, indent=2),
        encoding="utf-8",
    )
    prune_cache(cache_root)
    return {"apk": cached_apk, "source": "gradle", "fingerprint": fp, "cache_hit": False}


def _download_ci_apk(base: Path, target_dir: Path) -> Path:
    gh = shutil.which("gh")
    if not gh:
        raise RuntimeError("gh CLI not found; cannot download CI artifact.")
    runs = config.run_cmd(
        [gh, "run", "list", "--workflow=mobile-android.yml", "--status=success", "-L", "1", "--json", "databaseId"],
        cwd=base,
        timeout=30,
    )
    if runs["exit_code"] != 0:
        raise RuntimeError(f"gh run list failed: {runs['stderr'].strip()}")
    parsed = json.loads(runs["stdout"] or "[]")
    if not parsed:
        raise RuntimeError("No successful mobile-android.yml workflow runs found.")
    run_id = str(parsed[0]["databaseId"])
    target_dir.mkdir(parents=True, exist_ok=True)
    dl = config.run_cmd(
        [gh, "run", "download", run_id, "-n", "orbist-android-unsigned", "-D", str(target_dir)],
        cwd=base,
        timeout=180,
    )
    if dl["exit_code"] != 0:
        raise RuntimeError(f"gh run download {run_id} failed: {dl['stderr'].strip()}")
    apks = sorted(target_dir.rglob("*.apk"))
    if not apks:
        raise FileNotFoundError(f"No .apk found inside downloaded CI artifact at {target_dir}")
    out = target_dir / "app-debug.apk"
    if apks[0] != out:
        shutil.copy2(apks[0], out)
    return out
