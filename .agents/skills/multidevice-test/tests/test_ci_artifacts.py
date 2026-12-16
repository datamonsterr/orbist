"""Unit tests for CI release dry-run artifacts, serve-release --from-dir, run-round, and reporting."""

from __future__ import annotations

import gzip
import hashlib
import importlib.machinery
import importlib.util
import io
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

TESTS_DIR = Path(__file__).resolve().parent
SKILL_DIR = TESTS_DIR.parent
SCRIPTS_DIR = SKILL_DIR / "scripts"
HOSTS_DIR = SCRIPTS_DIR / "hosts"

sys.path.insert(0, str(SCRIPTS_DIR))

from lib.ci_artifacts import (  # noqa: E402
    CIArtifactsError,
    DispatchNotPermittedError,
    collect_archive_digests,
    fetch_ci_artifacts,
    reusable_run_for_sha,
    watch_run,
)
from lib.hosts_client import HostsClient
from lib.reporting import (  # noqa: E402
    build_finding_body,
    build_pr_summary_comment,
    build_report_plan,
    build_round_body,
    build_verify_fix_comment,
)


def _make_tar_gz(path: Path, payload: bytes, member_name: str = "orbist") -> str:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("wb") as raw, gzip.GzipFile(
        fileobj=raw, mode="wb", filename="", mtime=0
    ) as packed:
        with tarfile.open(fileobj=packed, mode="w", format=tarfile.USTAR_FORMAT) as tar:
            entry = tarfile.TarInfo(member_name)
            entry.size = len(payload)
            entry.mode = 0o755
            tar.addfile(entry, io.BytesIO(payload))
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _load_serve_release():
    saved_modules = sys.modules.copy()
    saved_path = sys.path.copy()
    try:
        sys.modules.pop("lib", None)
        sys.path.insert(0, str(HOSTS_DIR))
        loader = importlib.machinery.SourceFileLoader("hosts_serve_release_ci_test", str(HOSTS_DIR / "serve-release"))
        spec = importlib.util.spec_from_loader(loader.name, loader)
        assert spec is not None
        mod = importlib.util.module_from_spec(spec)
        loader.exec_module(mod)
        return mod, mod.lib
    finally:
        sys.path[:] = saved_path
        sys.modules.clear()
        sys.modules.update(saved_modules)


X86 = "binaries (ubuntu-24.04, linux, x86_64)"
ARM = "binaries (ubuntu-24.04-arm, linux, arm64)"
WIN = "binaries (windows-2025, windows, x86_64)"


def _view(sha, outcomes, status="in_progress"):
    jobs = [{"name": name, "status": "completed" if result else "in_progress",
             "conclusion": result} for name, result in outcomes.items()]
    return subprocess.CompletedProcess([], 0, json.dumps(
        {"status": status, "headSha": sha, "jobs": jobs}
    ), "")


class CIArtifactsTests(unittest.TestCase):
    def test_poll_deadline_and_progress(self):
        runner = mock.Mock(return_value=subprocess.CompletedProcess(
            [], 0, json.dumps(dict(status="in_progress", headSha="abc")), ""
        ))
        sleep = mock.Mock()
        with (
            mock.patch("lib.ci_artifacts.time.monotonic", side_effect=[0, 0, 1, 10]),
            mock.patch("sys.stderr", new_callable=io.StringIO) as err,
            self.assertRaisesRegex(CIArtifactsError, "Timed out"),
        ):
            watch_run("owner/repo", "123", head_sha="abc", timeout_seconds=10,
                      runner=runner, sleep_fn=sleep)
        self.assertIn("123: in_progress", err.getvalue())
        self.assertEqual(runner.call_args.kwargs["timeout"], 10)
        sleep.assert_called_once_with(9)

    def test_poll_ignores_unrelated_failures_and_pending_jobs(self):
        runner = mock.Mock(return_value=_view("abc", {
            X86: "success", WIN: "failure", ARM: None, "check": "success",
        }))
        jobs = watch_run("owner/repo", "123", head_sha="abc", runner=runner)
        self.assertEqual(set(jobs["waited_jobs"]), {X86, "check"})
        self.assertEqual(jobs["ignored_jobs"][WIN]["conclusion"], "failure")
        self.assertIsNone(jobs["ignored_jobs"][ARM]["conclusion"])
        self.assertEqual(runner.call_args.args[0][-1], "status,headSha,jobs")
        self.assertEqual(runner.call_args.kwargs["timeout"], 30)

    def test_poll_rejects_wrong_commit_failed_or_missing_job(self):
        for view, error in [
            (_view("other", {X86: "success"}), "differs"),
            (_view("abc", {X86: "failure", WIN: None}), "failure"),
            (_view("abc", {"check": "cancelled"}), "cancelled"),
            (_view("abc", {WIN: "success"}, "completed"), "missing required"),
        ]:
            runner = mock.Mock(return_value=view)
            with self.assertRaisesRegex(CIArtifactsError, error):
                watch_run("owner/repo", "123", head_sha="abc", runner=runner)
            runner.assert_called_once()

    def test_poll_waits_for_required_targets_and_check(self):
        runner = mock.Mock(side_effect=[
            _view("abc", {X86: None}),
            _view("abc", {X86: "success", ARM: None}),
            _view("abc", {X86: "success", ARM: "success", "check": None}),
            _view("abc", {X86: "success", ARM: "success", "check": "success"}),
        ])
        sleep = mock.Mock()
        watch_run("owner/repo", "123", head_sha="abc", runner=runner,
                  arches=("x86_64", "arm64"), sleep_fn=sleep)
        self.assertEqual(sleep.call_args_list, [mock.call(20)] * 3)

    def test_tier_arches(self):
        client = HostsClient(HOSTS_DIR)
        with mock.patch.object(client, "_invoke") as invoke:
            invoke.return_value = {"architectures": {"tophost": "x86_64"}}
            self.assertEqual(client.release_arches("containers", desktop_only=False), ("x86_64",))
            invoke.assert_called_with("init", ["containers", "--architectures"], timeout=45)
            invoke.return_value = {"architectures": {"dat-home": "arm64", "tophost": "x86_64"}}
            self.assertEqual(client.release_arches("both", desktop_only=False), ("x86_64", "arm64"))
            invoke.assert_called_with("init", ["real", "--architectures"], timeout=45)

    def test_fetch_ci_artifacts_parses_run_url_watches_and_downloads(self) -> None:
        calls: list[list[str]] = []

        def fake_runner(cmd: list[str], *, timeout: int = 120) -> subprocess.CompletedProcess[str]:
            calls.append(cmd)
            if cmd[:3] == ["gh", "pr", "view"]:
                return subprocess.CompletedProcess(cmd, 0, json.dumps({"headRefName": "fix/55-headless-glibc-baseline"}), "")
            if cmd[:3] == ["gh", "run", "list"]:
                return subprocess.CompletedProcess(cmd, 0, "[]", "")
            if cmd[:3] == ["gh", "workflow", "run"]:
                return subprocess.CompletedProcess(
                    cmd,
                    0,
                    "✓ Created workflow_dispatch event for release.yml at fix/55-headless-glibc-baseline\n"
                    "https://github.com/datamonsterr/orbist/actions/runs/987654321\n",
                    "",
                )
            if cmd[:3] == ["gh", "run", "view"]:
                return _view("deadbeef1234", {X86: "success", WIN: "failure"})
            if cmd[:3] == ["gh", "run", "download"]:
                dest = Path(cmd[cmd.index("-D") + 1])
                self.assertEqual(cmd[cmd.index("-n") + 1], "binary-linux-x86_64")
                _make_tar_gz(dest / "orbist-v0.0.0-linux-x86_64.tar.gz", b"desktop-bin")
                _make_tar_gz(dest / "orbist-v0.0.0-linux-x86_64-headless.tar.gz", b"headless-bin")
                return subprocess.CompletedProcess(cmd, 0, "", "")
            raise AssertionError(f"Unexpected command: {cmd}")

        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "ci-artifacts"
            meta = fetch_ci_artifacts(
                repo="datamonsterr/orbist",
                ref=None,
                pr_number=58,
                head_sha="deadbeef1234",
                dest_dir=dest,
                runner=fake_runner,
                sleep_fn=lambda _: None,
            )
            self.assertEqual(meta["source"], "ci")
            self.assertEqual(meta["ref"], "fix/55-headless-glibc-baseline")
            self.assertEqual(meta["run_id"], "987654321")
            self.assertEqual(meta["run_url"], "https://github.com/datamonsterr/orbist/actions/runs/987654321")
            self.assertIn("orbist-v0.0.0-linux-x86_64.tar.gz", meta["digests"])
            self.assertIn("orbist-v0.0.0-linux-x86_64-headless.tar.gz", meta["digests"])
            # Preflight binaries were extracted
            pbin = Path(meta["preflight_bin_dir"])
            self.assertEqual((pbin / "orbist").read_bytes(), b"desktop-bin")
            self.assertEqual((pbin / "orbist-headless").read_bytes(), b"headless-bin")
            self.assertEqual(meta["ignored_jobs"][WIN]["conclusion"], "failure")
            (dest / "update-manifest.json").write_text('{"artifacts": []}')
            with self.assertRaisesRegex(CIArtifactsError, "SHA-256"):
                collect_archive_digests(dest)
            # gh workflow run used --ref and -f dry_run=true
            dispatch_cmd = calls[2]
            self.assertEqual(
                dispatch_cmd,
                [
                    "gh", "workflow", "run", "release.yml",
                    "--repo", "datamonsterr/orbist",
                    "--ref", "fix/55-headless-glibc-baseline",
                    "-f", "dry_run=true",
                ],
            )

    def test_fetch_ci_artifacts_polls_run_list_by_sha_and_downloads_both_targets(self) -> None:
        list_calls = 0

        def fake_runner(cmd: list[str], *, timeout: int = 120) -> subprocess.CompletedProcess[str]:
            nonlocal list_calls
            if cmd[:3] == ["gh", "workflow", "run"]:
                return subprocess.CompletedProcess(cmd, 0, "✓ Created workflow_dispatch event\n", "")
            if cmd[:3] == ["gh", "run", "list"]:
                list_calls += 1
                if list_calls <= 2:
                    return subprocess.CompletedProcess(cmd, 0, "[]", "")
                return subprocess.CompletedProcess(
                    cmd,
                    0,
                    json.dumps(
                        [
                            {
                                "databaseId": 555123,
                                "url": "https://github.com/datamonsterr/orbist/actions/runs/555123",
                                "headSha": "cafebabe",
                                "status": "queued",
                                "conclusion": "",
                                "createdAt": "2099-01-01T00:00:00Z",
                            }
                        ]
                    ),
                    "",
                )
            if cmd[:3] == ["gh", "run", "view"]:
                return _view("cafebabe", {X86: "success", ARM: "success"})
            if cmd[:3] == ["gh", "run", "download"]:
                name = cmd[cmd.index("-n") + 1]
                self.assertIn(name, ("binary-linux-x86_64", "binary-linux-arm64"))
                dest = Path(cmd[cmd.index("-D") + 1])
                _make_tar_gz(dest / f"orbist-v0.0.0-{name[7:]}-headless.tar.gz", b"hl")
                return subprocess.CompletedProcess(cmd, 0, "", "")
            raise AssertionError(f"Unexpected command: {cmd}")

        with tempfile.TemporaryDirectory() as tmp:
            meta = fetch_ci_artifacts(
                repo="datamonsterr/orbist",
                ref="fix/55-headless-glibc-baseline",
                head_sha="cafebabe",
                arches=("x86_64", "arm64"),
                dest_dir=Path(tmp) / "ci",
                runner=fake_runner,
                sleep_fn=lambda _: None,
            )
            self.assertEqual(list_calls, 3)
            self.assertEqual(meta["run_id"], "555123")
            self.assertEqual(set(meta["digests"]), {
                "orbist-v0.0.0-linux-x86_64-headless.tar.gz", "orbist-v0.0.0-linux-arm64-headless.tar.gz",
            })

    def _reuse_runner(self, runs, calls, *, reused_download_fails=False, list_error=None):
        def fake_runner(cmd: list[str], *, timeout: int = 120) -> subprocess.CompletedProcess[str]:
            calls.append(cmd)
            if cmd[:3] == ["gh", "run", "list"]:
                if list_error is not None:
                    raise list_error
                return subprocess.CompletedProcess(cmd, 0, json.dumps(runs), "")
            if cmd[:3] == ["gh", "workflow", "run"]:
                return subprocess.CompletedProcess(
                    cmd, 0, "https://github.com/datamonsterr/orbist/actions/runs/77\n", ""
                )
            if cmd[:3] == ["gh", "run", "view"]:
                return _view("feedface", {X86: "success"})
            if cmd[:3] == ["gh", "run", "download"]:
                if reused_download_fails and "77" not in cmd:
                    return subprocess.CompletedProcess(cmd, 1, "", "no valid artifacts found to download")
                dest = Path(cmd[cmd.index("-D") + 1])
                _make_tar_gz(dest / "orbist-v0.0.0-linux-x86_64-headless.tar.gz", b"hl")
                return subprocess.CompletedProcess(cmd, 0, "", "")
            raise AssertionError(f"Unexpected command: {cmd}")

        return fake_runner

    def _fetch(self, runner):
        with tempfile.TemporaryDirectory() as tmp:
            return fetch_ci_artifacts(
                repo="datamonsterr/orbist",
                ref="main",
                head_sha="feedface",
                dest_dir=Path(tmp) / "ci",
                runner=runner,
                sleep_fn=lambda _: None,
            )

    def test_fetch_ci_artifacts_reuses_running_dry_run_for_same_sha(self) -> None:
        runs = [
            {"databaseId": 1, "url": "https://example.invalid/runs/1", "headSha": "feedface",
             "status": "completed", "conclusion": "failure", "createdAt": "2099-01-02T00:00:00Z",
             "displayTitle": "Desktop and source release (dry run)"},
            {"databaseId": 2, "url": "https://example.invalid/runs/2", "headSha": "feedface",
             "status": "in_progress", "conclusion": "", "createdAt": "2099-01-01T00:00:00Z",
             "displayTitle": "Desktop and source release (dry run)"},
        ]
        calls: list[list[str]] = []
        meta = self._fetch(self._reuse_runner(runs, calls))
        self.assertEqual(meta["run_id"], "2")
        self.assertFalse([cmd for cmd in calls if cmd[:3] == ["gh", "workflow", "run"]])

    def test_fetch_ci_artifacts_never_reuses_a_real_release_run(self) -> None:
        runs = [
            {"databaseId": 3, "url": "https://example.invalid/runs/3", "headSha": "feedface",
             "status": "completed", "conclusion": "success", "createdAt": "2099-01-03T00:00:00Z",
             "displayTitle": "Desktop and source release"},
        ]
        calls: list[list[str]] = []
        meta = self._fetch(self._reuse_runner(runs, calls))
        self.assertEqual(meta["run_id"], "77")
        self.assertTrue([cmd for cmd in calls if cmd[:3] == ["gh", "workflow", "run"]])

    def test_fetch_ci_artifacts_dispatches_again_when_reused_artifacts_expired(self) -> None:
        runs = [
            {"databaseId": 4, "url": "https://example.invalid/runs/4", "headSha": "feedface",
             "status": "completed", "conclusion": "success", "createdAt": "2099-01-04T00:00:00Z",
             "displayTitle": "Desktop and source release (dry run)"},
        ]
        calls: list[list[str]] = []
        meta = self._fetch(self._reuse_runner(runs, calls, reused_download_fails=True))
        self.assertEqual(meta["run_id"], "77")
        downloads = [cmd for cmd in calls if cmd[:3] == ["gh", "run", "download"]]
        self.assertIn("4", downloads[0])
        self.assertIn("77", downloads[-1])

    def test_reuse_lookup_treats_oserror_as_no_run(self) -> None:
        calls: list[list[str]] = []
        runner = self._reuse_runner([], calls, list_error=FileNotFoundError("gh"))
        self.assertIsNone(reusable_run_for_sha("datamonsterr/orbist", "feedface", runner=runner))

    def test_dispatch_not_permitted_raises_specific_error(self) -> None:
        def denied_runner(cmd: list[str], *, timeout: int = 120) -> subprocess.CompletedProcess[str]:
            return subprocess.CompletedProcess(
                cmd,
                1,
                "",
                "could not create workflow dispatch event: HTTP 403: Resource not accessible by integration",
            )

        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(DispatchNotPermittedError):
                fetch_ci_artifacts(
                    repo="datamonsterr/orbist",
                    ref="main",
                    head_sha="abc",
                    dest_dir=Path(tmp) / "ci",
                    runner=denied_runner,
                )


class ServeReleaseFromDirTests(unittest.TestCase):
    def test_from_dir_reuses_manifest_verifies_sha256_and_rewrites_urls(self) -> None:
        mod, lib = _load_serve_release()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "checkout"
            (target / "packaging" / "install").mkdir(parents=True)
            (target / "packaging" / "install" / "install.sh").write_text("#!/bin/sh\necho ok\n")

            from_dir = root / "ci-artifacts"
            sha_d = _make_tar_gz(from_dir / "orbist-v0.0.0-linux-x86_64.tar.gz", b"desktop-ci")
            sha_h = _make_tar_gz(from_dir / "orbist-v0.0.0-linux-x86_64-headless.tar.gz", b"headless-ci")
            (from_dir / "update-manifest.json").write_text(
                json.dumps(
                    {
                        "schemaVersion": 1,
                        "channel": "alpha",
                        "version": "v0.0.0",
                        "artifacts": [
                            {
                                "kind": "desktop",
                                "os": "linux",
                                "arch": "x86_64",
                                "url": "https://github.com/datamonsterr/orbist/releases/download/v0.0.0/orbist-v0.0.0-linux-x86_64.tar.gz",
                                "sha256": sha_d,
                            },
                            {
                                "kind": "headless",
                                "os": "linux",
                                "arch": "x86_64",
                                "url": "https://github.com/datamonsterr/orbist/releases/download/v0.0.0/orbist-v0.0.0-linux-x86_64-headless.tar.gz",
                                "sha256": sha_h,
                            },
                        ],
                    }
                ),
                encoding="utf-8",
            )

            state = root / "state"
            emitted: list[dict] = []
            with (
                mock.patch.object(lib, "state_dir", return_value=state),
                mock.patch.object(lib, "emit_json", side_effect=emitted.append),
            ):
                mod.main(
                    [
                        str(target),
                        "--from-dir",
                        str(from_dir),
                        "--base-url",
                        "https://thinkbook.ts.net:8443/orbist-test-release",
                    ]
                )

            payload = emitted[0]
            self.assertTrue(payload["ok"])
            self.assertEqual(payload["channel"], "alpha")
            self.assertEqual(payload["version"], "v0.0.0")
            self.assertEqual(payload["from_dir"], str(from_dir.resolve()))
            serve_dir = Path(payload["serve_dir"])
            served_manifest = json.loads((serve_dir / "update-manifest.json").read_text())
            by_kind = {a["kind"]: a for a in served_manifest["artifacts"]}
            self.assertEqual(
                by_kind["headless"]["url"],
                "https://thinkbook.ts.net:8443/orbist-test-release/orbist-v0.0.0-linux-x86_64-headless.tar.gz",
            )
            self.assertEqual(by_kind["headless"]["sha256"], sha_h)
            self.assertEqual(by_kind["desktop"]["sha256"], sha_d)
            self.assertEqual(
                hashlib.sha256((serve_dir / "orbist-v0.0.0-linux-x86_64-headless.tar.gz").read_bytes()).hexdigest(),
                sha_h,
            )

    def test_from_dir_regenerates_manifest_when_missing(self) -> None:
        mod, lib = _load_serve_release()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "checkout"
            target.mkdir()
            from_dir = root / "ci-artifacts"
            sha_h = _make_tar_gz(
                from_dir / "binary-linux-x86_64" / "orbist-v0.1.0-linux-x86_64-headless.tar.gz",
                b"headless-only",
            )

            state = root / "state"
            emitted: list[dict] = []
            with (
                mock.patch.object(lib, "state_dir", return_value=state),
                mock.patch.object(lib, "emit_json", side_effect=emitted.append),
            ):
                mod.main(
                    [
                        str(target),
                        "--from-dir",
                        str(from_dir),
                        "--no-serve",
                    ]
                )
            payload = emitted[0]
            self.assertEqual(payload["version"], "v0.1.0")
            self.assertEqual(len(payload["artifacts"]), 1)
            self.assertEqual(payload["artifacts"][0]["kind"], "headless")
            self.assertEqual(payload["artifacts"][0]["sha256"], sha_h)


class RunRoundCIArtifactsTests(unittest.TestCase):
    def test_scp_cannot_override_ci_install(self):
        runner = runpy.run_path(str(SCRIPTS_DIR / "run-round"))
        with self.assertRaises(SystemExit), mock.patch("sys.stderr", new_callable=io.StringIO):
            runner["parse_args"](["--pr", "58", "--artifacts", "ci", "--scp", "/tmp/bin"])

    def test_resolve_artifacts_defaults(self) -> None:
        runner = runpy.run_path(str(SCRIPTS_DIR / "run-round"))
        parse_args = runner["parse_args"]
        resolve = runner["_resolve_artifacts_mode"]

        self.assertEqual(resolve(parse_args(["--pr", "58", "--tier", "real"]), desktop_only=False), "ci")
        self.assertEqual(resolve(parse_args(["--pr", "58", "--tier", "containers"]), desktop_only=False), "local")
        self.assertEqual(
            resolve(parse_args(["--pr", "58", "--tier", "containers", "--artifacts", "ci"]), desktop_only=False),
            "ci",
        )
        self.assertEqual(
            resolve(parse_args(["--pr", "58", "--tier", "real", "--artifacts", "local"]), desktop_only=False),
            "local",
        )
        self.assertEqual(resolve(parse_args(["--pr", "58", "--tier", "real"]), desktop_only=True), "local")

    def test_ci_artifacts_skips_local_cargo_build_except_j12_snapshot_and_records_metadata(self) -> None:
        runner = runpy.run_path(str(SCRIPTS_DIR / "run-round"))
        main = runner["main"]
        client = mock.Mock()
        client.init.return_value = {"hosts": [{"name": "thinkbook"}]}
        client.serve_release.return_value = {
            "manifest_url": "https://thinkbook.ts.net:8443/orbist-test-release/update-manifest.json",
            "artifacts": [],
        }
        client.install.return_value = {"installed": ["orbist"]}
        client.collect_logs.return_value = {"exit_code": 0}
        client.exec.return_value = {"exit_code": 0, "stdout": "orbist 0.1.0\n", "stderr": ""}
        readiness = {
            "commands": {
                "orbist": {"options": ["--version"]},
                "{headless}": {"options": ["--version"]},
                "{headless} service-unit": {"options": ["--help"]},
            },
            "can_proceed": True,
            "status": "ready",
            "missing_cases": [],
            "missing_binaries": [],
        }

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            ci_dir = root / "rounds/ci-round/ci-artifacts"
            ci_dir.mkdir(parents=True)
            pbin = ci_dir / "preflight-bin"
            pbin.mkdir()
            client.release_arches.return_value = ("x86_64", "arm64")
            ci_meta = {
                "waited_jobs": {X86: {"status": "completed", "conclusion": "success"}},
                "ignored_jobs": {WIN: {"status": "completed", "conclusion": "failure"}},
                "source": "ci",
                "workflow": "release.yml",
                "ref": "fix/55-headless-glibc-baseline",
                "head_sha": "abc1234",
                "run_id": "424242",
                "run_url": "https://github.com/datamonsterr/orbist/actions/runs/424242",
                "artifacts_dir": str(ci_dir),
                "preflight_bin_dir": str(pbin),
                "digests": {
                    "orbist-v0.0.0-linux-x86_64-headless.tar.gz": "a" * 64,
                },
            }
            build_release = mock.Mock(return_value=False)
            build_snapshot = mock.Mock(return_value=True)
            fetch_mock = mock.Mock(return_value=ci_meta)
            eval_mock = mock.Mock(return_value=readiness)
            with (
                mock.patch.dict(
                    main.__globals__,
                    STATE_DIR=root,
                    _prepare_worktree=mock.Mock(return_value=root),
                    _build_release=build_release,
                    _build_snapshot=build_snapshot,
                    fetch_ci_artifacts=fetch_mock,
                    detect_repo=mock.Mock(return_value="datamonsterr/orbist"),
                    HostsClient=mock.Mock(return_value=client),
                    evaluate_readiness=eval_mock,
                    _git_sha=mock.Mock(return_value="abc1234"),
                    _open_pr=mock.Mock(return_value=None),
                ),
                mock.patch("sys.stdout", new_callable=io.StringIO) as out,
                mock.patch("sys.stderr", new_callable=io.StringIO),
            ):
                main(["--pr", "58", "--tier", "real", "--only", "J01,J12", "--round-id", "ci-round"])

            self.assertEqual(fetch_mock.call_args.kwargs["arches"], ("x86_64", "arm64"))
            build_release.assert_not_called()
            build_snapshot.assert_called_once_with(root)
            client.serve_release.assert_called_once_with(root, from_dir=ci_dir)
            self.assertEqual(eval_mock.call_args.kwargs["bin_dir"], pbin)

            out_payload = json.loads(out.getvalue())
            round_data = json.loads(Path(out_payload["round_json"]).read_text())
            self.assertEqual(round_data["artifacts"]["source"], "ci")
            for key in ("waited_jobs", "ignored_jobs"):
                self.assertEqual(round_data["artifacts"][key], ci_meta[key])
            self.assertEqual(round_data["artifacts"]["run_url"], ci_meta["run_url"])
            self.assertEqual(round_data["artifacts"]["digests"], ci_meta["digests"])

            report_md = Path(out_payload["report_md"]).read_text()
            self.assertIn(ci_meta["run_url"], report_md)
            self.assertIn("a" * 64, report_md)

    def test_dispatch_denied_falls_back_to_local_with_visible_warning(self) -> None:
        runner = runpy.run_path(str(SCRIPTS_DIR / "run-round"))
        main = runner["main"]
        client = mock.Mock()
        client.init.return_value = {"hosts": [{"name": "thinkbook"}]}
        client.serve_release.return_value = {
            "manifest_url": "https://thinkbook.ts.net:8443/orbist-test-release/update-manifest.json",
            "artifacts": [
                {
                    "kind": "headless",
                    "url": "https://thinkbook.ts.net:8443/orbist-test-release/orbist-v0.0.0-linux-x86_64-headless.tar.gz",
                    "sha256": "b" * 64,
                }
            ],
        }
        client.install.return_value = {"installed": ["orbist"]}
        client.exec.return_value = {"exit_code": 0, "stdout": "ok\n", "stderr": ""}
        readiness = {
            "commands": {"orbist": {"options": []}, "{headless}": {"options": []}},
            "can_proceed": True,
            "status": "ready",
            "missing_cases": [],
            "missing_binaries": [],
        }

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            build_release = mock.Mock(return_value=False)
            with (
                mock.patch.dict(
                    main.__globals__,
                    STATE_DIR=root,
                    _prepare_worktree=mock.Mock(return_value=root),
                    _build_release=build_release,
                    fetch_ci_artifacts=mock.Mock(
                        side_effect=runner["DispatchNotPermittedError"]("HTTP 403 forbidden")
                    ),
                    detect_repo=mock.Mock(return_value="datamonsterr/orbist"),
                    HostsClient=mock.Mock(return_value=client),
                    evaluate_readiness=mock.Mock(return_value=readiness),
                    _git_sha=mock.Mock(return_value="abc1234"),
                    _open_pr=mock.Mock(return_value=None),
                ),
                mock.patch("sys.stdout", new_callable=io.StringIO) as out,
                mock.patch("sys.stderr", new_callable=io.StringIO) as err,
            ):
                main(["--pr", "58", "--tier", "real", "--only", "J01", "--round-id", "fallback-round"])

            self.assertIn("WARNING:", err.getvalue())
            self.assertIn("falling back to --artifacts local", err.getvalue())
            build_release.assert_called_once_with(root, snapshot=False)
            client.serve_release.assert_called_once_with(root)

            round_data = json.loads(Path(json.loads(out.getvalue())["round_json"]).read_text())
            self.assertEqual(round_data["artifacts"]["source"], "local")
            self.assertEqual(round_data["artifacts"]["requested"], "ci")
            self.assertIn("403", round_data["artifacts"]["fallback_reason"])
            self.assertEqual(
                round_data["artifacts"]["digests"]["orbist-v0.0.0-linux-x86_64-headless.tar.gz"],
                "b" * 64,
            )


class ReportingArtifactsTests(unittest.TestCase):
    def test_report_bodies_include_ci_run_url_and_digests_in_input_context(self) -> None:
        run_url = "https://github.com/datamonsterr/orbist/actions/runs/777888"
        digest = "c" * 64
        artifacts = {
            "source": "ci",
            "ref": "fix/55-headless-glibc-baseline",
            "run_url": run_url,
            "digests": {
                "orbist-v0.0.0-linux-x86_64-headless.tar.gz": digest,
            },
        }
        round_data = {
            "round_id": "20261215T200000Z",
            "date": "2026-12-15",
            "pr_number": 58,
            "branch": "fix/55-headless-glibc-baseline",
            "sha": "1234567890abcdef",
            "tier": "real",
            "coordinator": "thinkbook",
            "partial": False,
            "overall_result": "fail",
            "artifacts": artifacts,
            "journeys": [
                {
                    "id": "J01",
                    "title": "Install",
                    "spec_cases": ["N08"],
                    "tier": "real",
                    "coordinator": "thinkbook",
                    "status": "fail",
                    "steps": [],
                }
            ],
            "findings": [
                {
                    "kind": "bug",
                    "failure_class": "product",
                    "case": "N08",
                    "journey_id": "J01",
                    "title": "glibc mismatch",
                }
            ],
        }
        round_body = build_round_body(round_data, [])
        self.assertIn("Input context (artifacts)", round_body)
        self.assertIn(run_url, round_body)
        self.assertIn(digest, round_body)

        finding_body, _ = build_finding_body(round_data["findings"][0], [], artifacts=artifacts)
        self.assertIn("### Input context", finding_body)
        self.assertIn(run_url, finding_body)
        self.assertIn(digest, finding_body)

        plan = build_report_plan(round_data, repo="datamonsterr/orbist")
        self.assertIn(run_url, plan["findings"][0]["create_payload"]["body"])
        self.assertIn(digest, plan["findings"][0]["create_payload"]["body"])

        pr_comment = build_pr_summary_comment(round_data, "#99", [], [])
        self.assertIn(run_url, pr_comment)

        verify_comment = build_verify_fix_comment(
            round_data,
            {"filed_issues": {"round_issue_number": 99}},
            pr_number=58,
            passed=True,
            reasons=[],
            matched_issues=[55],
            canaries=[],
        )
        self.assertIn(run_url, verify_comment)
        self.assertIn(digest, verify_comment)


if __name__ == "__main__":
    unittest.main()
