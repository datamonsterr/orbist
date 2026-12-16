"""Fetch release-parity build artifacts from GitHub Actions `release.yml` dry runs."""

from __future__ import annotations

import datetime as dt
import hashlib
import json
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import time
from typing import Any, Callable
import zipfile

ARCHIVE_RE = re.compile(
    r"^orbist-(?P<version>v[0-9]+\.[0-9]+\.[0-9]+(?:-alpha\.[0-9]+)?)"
    r"-(?P<os>linux|macos|windows)-(?P<arch>x86_64|arm64)"
    r"(?P<headless>-headless)?\.(?P<ext>tar\.gz|zip)$"
)
RUN_URL_RE = re.compile(r"https://github\.com/[^/\s]+/[^/\s]+/actions/runs/(\d+)")
DISPATCH_DENIED_MARKERS = (
    "403",
    "forbidden",
    "not permitted",
    "resource not accessible",
    "must have",
    "permission",
    "workflow does not have",
    "http 404",
    "not found",
    "authentication",
    "not logged into any github",
)

RunnerFn = Callable[..., subprocess.CompletedProcess[str]]


class CIArtifactsError(RuntimeError):
    """Raised when fetching or validating CI release artifacts fails."""


class DispatchNotPermittedError(CIArtifactsError):
    """Raised when `gh workflow run` is not permitted for the current token/user."""


def _default_runner(cmd: list[str], *, timeout: int = 120) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=False,
    )


def host_os_arch() -> tuple[str, str]:
    sys_name = platform.system().lower()
    os_name = "macos" if sys_name == "darwin" else sys_name
    machine = platform.machine().lower()
    if machine in ("x86_64", "amd64"):
        arch = "x86_64"
    elif machine in ("arm64", "aarch64"):
        arch = "arm64"
    else:
        arch = machine
    return os_name, arch


def _is_dispatch_denied(detail: str) -> bool:
    lower = detail.lower()
    return any(marker in lower for marker in DISPATCH_DENIED_MARKERS)


def resolve_pr_ref(
    repo: str,
    pr_number: int,
    *,
    runner: RunnerFn = _default_runner,
) -> str:
    """Resolve the head branch name for a GitHub PR so `gh workflow run --ref` can target it."""
    try:
        proc = runner(
            [
                "gh",
                "pr",
                "view",
                str(pr_number),
                "--repo",
                repo,
                "--json",
                "headRefName",
            ],
            timeout=30,
        )
    except OSError as exc:
        raise DispatchNotPermittedError(f"gh CLI unavailable: {exc}") from exc
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout).strip()
        if _is_dispatch_denied(detail):
            raise DispatchNotPermittedError(f"gh pr view #{pr_number} failed: {detail}")
        raise CIArtifactsError(f"gh pr view #{pr_number} failed: {detail}")
    try:
        data = json.loads(proc.stdout)
    except json.JSONDecodeError as exc:
        raise CIArtifactsError(f"Invalid JSON from gh pr view #{pr_number}: {exc}") from exc
    ref = str(data.get("headRefName") or "").strip()
    if not ref:
        raise CIArtifactsError(f"PR #{pr_number} did not return headRefName")
    return ref


def dispatch_release_dry_run(
    repo: str,
    ref: str,
    *,
    workflow: str = "release.yml",
    channel: str | None = None,
    runner: RunnerFn = _default_runner,
) -> tuple[str | None, str | None]:
    """Dispatch `release.yml` with `dry_run=true` and return `(run_id, run_url)` if printed."""
    cmd = [
        "gh",
        "workflow",
        "run",
        workflow,
        "--repo",
        repo,
        "--ref",
        ref,
        "-f",
        "dry_run=true",
    ]
    if channel:
        cmd.extend(["-f", f"channel={channel}"])
    try:
        proc = runner(cmd, timeout=60)
    except OSError as exc:
        raise DispatchNotPermittedError(f"gh CLI unavailable: {exc}") from exc

    combined = f"{proc.stdout or ''}\n{proc.stderr or ''}".strip()
    if proc.returncode != 0:
        if _is_dispatch_denied(combined):
            raise DispatchNotPermittedError(
                f"workflow_dispatch not permitted for {workflow} on {ref}: {combined}"
            )
        raise CIArtifactsError(
            f"gh workflow run {workflow} --ref {ref} failed (exit {proc.returncode}): {combined}"
        )

    match = RUN_URL_RE.search(combined)
    if match:
        return match.group(1), match.group(0)
    return None, None


def _parse_iso_utc(raw: str | None) -> dt.datetime | None:
    if not raw:
        return None
    text = raw.strip()
    if text.endswith("Z"):
        text = text[:-1] + "+00:00"
    try:
        parsed = dt.datetime.fromisoformat(text)
    except ValueError:
        return None
    if parsed.tzinfo is None:
        return parsed.replace(tzinfo=dt.timezone.utc)
    return parsed.astimezone(dt.timezone.utc)


def find_run_for_sha(
    repo: str,
    head_sha: str,
    *,
    workflow: str = "release.yml",
    after_utc: dt.datetime | None = None,
    attempts: int = 18,
    interval_seconds: float = 5.0,
    runner: RunnerFn = _default_runner,
    sleep_fn: Callable[[float], None] = time.sleep,
) -> tuple[str, str]:
    """Poll `gh run list` until a workflow_dispatch run matching `head_sha` appears."""
    cmd = [
        "gh",
        "run",
        "list",
        "--repo",
        repo,
        "--workflow",
        workflow,
        "--event",
        "workflow_dispatch",
        "--commit",
        head_sha,
        "--limit",
        "10",
        "--json",
        "databaseId,url,headSha,status,conclusion,createdAt",
    ]
    cutoff = (after_utc - dt.timedelta(seconds=15)) if after_utc else None
    last_error = ""
    for attempt in range(max(1, attempts)):
        proc = runner(cmd, timeout=30)
        if proc.returncode != 0:
            last_error = (proc.stderr or proc.stdout).strip()
        else:
            try:
                runs = json.loads(proc.stdout or "[]")
            except json.JSONDecodeError as exc:
                last_error = f"invalid JSON from gh run list: {exc}"
                runs = []
            if isinstance(runs, list):
                matches = []
                for item in runs:
                    if not isinstance(item, dict):
                        continue
                    sha = str(item.get("headSha") or "").strip()
                    if head_sha and sha and sha != head_sha:
                        continue
                    created = _parse_iso_utc(item.get("createdAt"))
                    if cutoff is not None and created is not None and created < cutoff:
                        continue
                    if item.get("databaseId") and item.get("url"):
                        matches.append((created or dt.datetime.min.replace(tzinfo=dt.timezone.utc), item))
                if matches:
                    matches.sort(key=lambda pair: pair[0], reverse=True)
                    chosen = matches[0][1]
                    return str(chosen["databaseId"]), str(chosen["url"])
        if attempt + 1 < attempts:
            print(f"Looking for {workflow} run for {head_sha} ({attempt + 1}/{attempts})",
                  file=sys.stderr, flush=True)
            sleep_fn(interval_seconds)

    detail = f" ({last_error})" if last_error else ""
    raise CIArtifactsError(
        f"Timed out waiting for {workflow} workflow_dispatch run for SHA {head_sha}{detail}"
    )


def reusable_run_for_sha(
    repo: str,
    head_sha: str,
    *,
    workflow: str = "release.yml",
    runner: RunnerFn = _default_runner,
) -> tuple[str, str] | None:
    """Return the newest dry run for `head_sha` that is still running or succeeded."""
    if not head_sha:
        return None
    try:
        proc = runner(
            [
                "gh", "run", "list", "--repo", repo, "--workflow", workflow,
                "--event", "workflow_dispatch", "--commit", head_sha, "--limit", "10",
                "--json", "databaseId,url,headSha,status,conclusion,createdAt,displayTitle",
            ],
            timeout=30,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if proc.returncode != 0:
        return None
    try:
        runs = json.loads(proc.stdout or "[]")
    except json.JSONDecodeError:
        return None
    candidates = []
    for item in runs if isinstance(runs, list) else []:
        if not isinstance(item, dict) or str(item.get("headSha") or "").strip() != head_sha:
            continue
        if str(item.get("conclusion") or "") not in ("", "success"):
            continue
        if "(dry run)" not in str(item.get("displayTitle") or ""):
            continue
        if item.get("databaseId") and item.get("url"):
            created = _parse_iso_utc(item.get("createdAt"))
            candidates.append((created or dt.datetime.min.replace(tzinfo=dt.timezone.utc), item))
    if not candidates:
        return None
    candidates.sort(key=lambda pair: pair[0], reverse=True)
    chosen = candidates[0][1]
    return str(chosen["databaseId"]), str(chosen["url"])


def _job_progress(run: dict, arches: tuple[str, ...]) -> tuple[dict, list[str]]:
    waited, ignored = {}, {}
    missing = set(arches)
    pending = []
    for job in run.get("jobs", []):
        name = job["name"]
        match = re.fullmatch(r"binaries \([^,]+,\s*linux,\s*(x86_64|arm64)\)", name)
        needed = name == "check" or (match and match[1] in arches)
        conclusion = job.get("conclusion") or None
        (waited if needed else ignored)[name] = {
            "status": job["status"], "conclusion": conclusion,
        }
        if not needed:
            continue
        if match:
            missing.discard(match[1])
        if job["status"] != "completed":
            pending.append(name)
        elif conclusion != "success":
            raise CIArtifactsError(f"{name} failed: {conclusion}")
    pending.extend(f"linux-{arch}" for arch in sorted(missing))
    return {"waited_jobs": waited, "ignored_jobs": ignored}, pending


def watch_run(
    repo: str,
    run_id: str,
    *,
    run_url: str = "",
    timeout_seconds: int = 1500,
    head_sha: str,
    arches: tuple[str, ...] = ("x86_64",),
    runner: RunnerFn = _default_runner,
    sleep_fn: Callable[[float], None] = time.sleep,
) -> dict:
    """Wait for check and requested Linux binaries, regardless of other jobs."""
    label = f"CI release dry-run {run_url or run_id}"
    cmd = ["gh", "run", "view", run_id, "--repo", repo,
           "--json", "status,headSha,jobs"]
    deadline = time.monotonic() + timeout_seconds
    while (remaining := deadline - time.monotonic()) > 0:
        try:
            proc = runner(cmd, timeout=min(30, remaining))
            if proc.returncode:
                status = f"poll failed: {(proc.stderr or proc.stdout).strip()[:300]}"
            else:
                run = json.loads(proc.stdout)
                if run.get("headSha") != head_sha:
                    raise CIArtifactsError(
                        f"{label} SHA {run.get('headSha')} differs from checkout {head_sha}"
                    )
                status = run["status"]
                try:
                    jobs, pending = _job_progress(run, arches)
                except CIArtifactsError as exc:
                    raise CIArtifactsError(f"{label}: {exc}") from exc
                if not pending:
                    print(f"{label}: required jobs succeeded", file=sys.stderr, flush=True)
                    return jobs
                status += f", waiting for {', '.join(pending)}"
                if run["status"] == "completed":
                    raise CIArtifactsError(f"{label}: missing required jobs: {', '.join(pending)}")
        except (subprocess.TimeoutExpired, json.JSONDecodeError) as exc:
            status = f"poll failed: {exc}"
        print(f"{label}: {status} ({int(remaining)}s left)", file=sys.stderr, flush=True)
        sleep_fn(max(0, min(20, deadline - time.monotonic())))
    raise CIArtifactsError(f"Timed out after {timeout_seconds}s waiting for {label}")


def download_run_artifacts(
    repo: str,
    run_id: str,
    dest_dir: Path,
    *,
    arches: tuple[str, ...] = ("x86_64",),
    runner: RunnerFn = _default_runner,
) -> Path:
    """Download only the per-target archives produced by the required jobs."""
    if dest_dir.exists():
        shutil.rmtree(dest_dir)
    dest_dir.mkdir(parents=True, exist_ok=True)
    for arch in arches:
        name = f"binary-linux-{arch}"
        target = dest_dir / name
        target.mkdir()
        proc = runner(
            ["gh", "run", "download", run_id, "--repo", repo, "-n", name, "-D", str(target)],
            timeout=900,
        )
        if proc.returncode:
            detail = (proc.stderr or proc.stdout).strip()
            raise CIArtifactsError(f"Failed to download {name} for CI run {run_id}: {detail[:500]}")
        if not any(ARCHIVE_RE.fullmatch(path.name).group("os", "arch") == ("linux", arch)
                   for path in find_archives(target)):
            raise CIArtifactsError(f"No matching archives in {name} for CI run {run_id}")
    return dest_dir


def find_archives(root_dir: Path) -> list[Path]:
    """Return sorted release archive files under `root_dir` (flat or nested)."""
    found: dict[str, Path] = {}
    if not root_dir.is_dir():
        return []
    for path in sorted(root_dir.rglob("*")):
        if path.is_file() and ARCHIVE_RE.fullmatch(path.name):
            if path.name in found:
                raise CIArtifactsError(f"Duplicate archive: {path.name}")
            found[path.name] = path
    return [found[name] for name in sorted(found)]


def collect_archive_digests(root_dir: Path) -> dict[str, str]:
    """Return `{archive_filename: sha256_hex}` for all release archives under `root_dir`."""
    digests: dict[str, str] = {}
    for archive in find_archives(root_dir):
        digests[archive.name] = hashlib.sha256(archive.read_bytes()).hexdigest()
    manifest = root_dir / "update-manifest.json"
    if manifest.is_file():
        try:
            entries = json.loads(manifest.read_text())["artifacts"]
            expected = {entry["url"].rsplit("/", 1)[-1]: entry["sha256"] for entry in entries}
        except (KeyError, TypeError, ValueError, AttributeError) as exc:
            raise CIArtifactsError(f"Invalid {manifest}: {exc}") from exc
        if expected != digests:
            raise CIArtifactsError(f"Archive SHA-256 digests do not match {manifest}")
    return digests


def _extract_single_binary(archive_path: Path, dest_path: Path) -> None:
    dest_path.parent.mkdir(parents=True, exist_ok=True)
    if archive_path.name.endswith(".zip"):
        with zipfile.ZipFile(archive_path, "r") as zf:
            members = [m for m in zf.infolist() if not m.is_dir()]
            if not members:
                raise CIArtifactsError(f"Empty zip archive: {archive_path}")
            dest_path.write_bytes(zf.read(members[0]))
    else:
        with tarfile.open(archive_path, "r:gz") as tf:
            members = [m for m in tf.getmembers() if m.isfile()]
            if not members:
                raise CIArtifactsError(f"Empty tar.gz archive: {archive_path}")
            extracted = tf.extractfile(members[0])
            if extracted is None:
                raise CIArtifactsError(f"Unable to extract member from {archive_path}")
            dest_path.write_bytes(extracted.read())
    dest_path.chmod(0o755)


def extract_preflight_binaries(
    artifacts_dir: Path,
    bin_dir: Path,
    *,
    os_name: str | None = None,
    arch: str | None = None,
) -> Path:
    """Extract host-matching desktop and headless binaries for preflight `--help` discovery."""
    host_os, host_arch = host_os_arch()
    target_os = os_name or host_os
    target_arch = arch or host_arch
    bin_dir.mkdir(parents=True, exist_ok=True)

    desktop_archive: Path | None = None
    headless_archive: Path | None = None
    for archive in find_archives(artifacts_dir):
        match = ARCHIVE_RE.match(archive.name)
        if not match:
            continue
        if match.group("os") != target_os or match.group("arch") != target_arch:
            continue
        if match.group("headless"):
            headless_archive = archive
        else:
            desktop_archive = archive

    desktop_name = "orbist.exe" if target_os == "windows" else "orbist"
    if desktop_archive is None and headless_archive is None:
        raise CIArtifactsError(f"No CI archives for preflight host {target_os}-{target_arch}")
    if desktop_archive is not None:
        _extract_single_binary(desktop_archive, bin_dir / desktop_name)
    if headless_archive is not None:
        _extract_single_binary(headless_archive, bin_dir / "orbist-headless")
        if desktop_archive is None:
            _extract_single_binary(headless_archive, bin_dir / desktop_name)
    return bin_dir


def fetch_ci_artifacts(
    *,
    repo: str,
    ref: str | None,
    head_sha: str,
    dest_dir: Path,
    pr_number: int | None = None,
    arches: tuple[str, ...] = ("x86_64",),
    workflow: str = "release.yml",
    channel: str | None = None,
    timeout_seconds: int = 1500,
    runner: RunnerFn = _default_runner,
    sleep_fn: Callable[[float], None] = time.sleep,
) -> dict[str, Any]:
    """Dispatch `release.yml` dry run, wait for required jobs, download, and digest artifacts."""
    effective_ref = ref
    if not effective_ref:
        if pr_number is None:
            raise CIArtifactsError("Either ref or pr_number is required to dispatch CI artifacts")
        effective_ref = resolve_pr_ref(repo, pr_number, runner=runner)

    reused = None if channel else reusable_run_for_sha(repo, head_sha, workflow=workflow, runner=runner)
    if reused:
        run_id, run_url = reused
        print(f"Reusing {workflow} dry run {run_url} for {head_sha[:12]}", file=sys.stderr, flush=True)
        try:
            jobs = watch_run(
                repo,
                run_id,
                run_url=run_url,
                arches=arches,
                head_sha=head_sha,
                sleep_fn=sleep_fn,
                timeout_seconds=timeout_seconds,
                runner=runner,
            )
            download_run_artifacts(repo, run_id, dest_dir, arches=arches, runner=runner)
        except (CIArtifactsError, OSError, subprocess.SubprocessError) as exc:
            print(f"Reused dry run unusable ({exc}); dispatching a new one", file=sys.stderr, flush=True)
            shutil.rmtree(dest_dir, ignore_errors=True)
        else:
            return _artifact_result(
                dest_dir,
                run_id=run_id,
                run_url=run_url,
                ref=effective_ref,
                head_sha=head_sha,
                jobs=jobs,
                workflow=workflow,
            )
    dispatched_at = dt.datetime.now(dt.timezone.utc)
    run_id, run_url = dispatch_release_dry_run(
        repo,
        effective_ref,
        workflow=workflow,
        channel=channel,
        runner=runner,
    )
    if not run_id or not run_url:
        run_id, run_url = find_run_for_sha(
            repo,
            head_sha,
            workflow=workflow,
            after_utc=dispatched_at,
            runner=runner,
            sleep_fn=sleep_fn,
        )

    jobs = watch_run(
        repo,
        run_id,
        run_url=run_url,
        arches=arches,
        head_sha=head_sha,
        sleep_fn=sleep_fn,
        timeout_seconds=timeout_seconds,
        runner=runner,
    )
    download_run_artifacts(repo, run_id, dest_dir, arches=arches, runner=runner)
    return _artifact_result(
        dest_dir,
        run_id=run_id,
        run_url=run_url,
        ref=effective_ref,
        head_sha=head_sha,
        jobs=jobs,
        workflow=workflow,
    )


def _artifact_result(
    dest_dir: Path,
    *,
    run_id: str,
    run_url: str,
    ref: str,
    head_sha: str,
    jobs: dict[str, Any],
    workflow: str,
) -> dict[str, Any]:
    digests = collect_archive_digests(dest_dir)
    if not digests:
        raise CIArtifactsError(
            f"CI run {run_id} ({run_url}) produced no release archives in {dest_dir}"
        )

    preflight_bin_dir = extract_preflight_binaries(dest_dir, dest_dir / "preflight-bin")

    return {
        **jobs,
        "source": "ci",
        "workflow": workflow,
        "ref": ref,
        "head_sha": head_sha,
        "run_id": run_id,
        "run_url": run_url,
        "artifacts_dir": str(dest_dir),
        "preflight_bin_dir": str(preflight_bin_dir),
        "digests": digests,
    }
