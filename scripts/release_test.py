import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
from textwrap import dedent
import unittest
import zipfile

DIST = Path("dist")


class ReleaseTest(unittest.TestCase):
    def test_identity(self):
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "outputs"
            for kind, ref, channel, dry, expected in [
                ("branch", "main", "stable", True, "v0.0.0"),
                ("branch", "main", "stable", False, None),
                ("tag", "v2.0.0", "alpha", False, None),
                ("tag", "v2.0.0-alpha.1", "stable", False, None),
                ("tag", "v2.0.0-alpha.1", "", False, "v2.0.0-alpha.1"),
                ("tag", "v2.0.0", "stable", False, "v2.0.0"),
            ]:
                output.write_text("")
                result = subprocess.run(["bash", "scripts/release-identity"], capture_output=True,
                    env=dict(os.environ, GITHUB_OUTPUT=str(output), GITHUB_REF_TYPE=kind,
                             GITHUB_REF_NAME=ref, CHANNEL=channel, DRY_RUN=str(dry).lower(), SIGNING="true"))
                self.assertEqual(result.returncode == 0, bool(expected), ref)
                if expected:
                    self.assertEqual(output.read_text().splitlines(), [
                        f"version={expected}", f"channel={channel or 'alpha'}",
                        f"signed={str(not dry).lower()}"])
        workflow = Path(".github/workflows/release.yml").read_text()
        before, publish = workflow.split("\n  publish:")
        self.assertIn("uses: ./.github/workflows/ci.yml", before)
        identity, ci = before.split("\n  ci:")
        self.assertIn("if: github.event_name == 'push' && github.ref_type == 'tag'", identity)
        if shutil.which("jq"):
            self.verify_ci_lookup(identity.split("id: main")[1].split("run: |")[1])
        self.assertIn("if: needs.identity.outputs.reuse != 'true'", ci.split("\n  check:")[0])
        self.assertIn('run: test "${{ needs.ci.result }}" = success', ci)
        self.assertIn("if: &reuse needs.identity.outputs.reuse == 'true'", ci)
        self.assertIn("uses: ./.github/actions/source\n        if: *reuse", ci)
        self.assertIn("needs.check.result == 'success'", ci.split("\n  build:")[1].split("environment:")[0])
        source = Path(".github/actions/source/action.yml").read_text()
        self.assertIn("name: orbist-source-${{ github.sha }}", source)
        self.assertIn("sha256sum --check SHA256SUMS", source)
        debian = Path(".github/actions/release-debian/action.yml").read_text()
        self.assertIn("release-debian-${{ runner.arch }}-${{ steps.base.outputs.digest }}", debian)
        save = "if: github.ref == 'refs/heads/main' && steps.base.outputs.digest != ''"
        self.assertEqual(debian.count(save), 2)
        self.assertNotIn("&save", debian)
        self.assertIn(save + " && steps.image.outputs.cache-hit != 'true'\n      uses: actions/cache/save@", debian)
        self.assertIn("if: github.ref == 'refs/heads/main'", before.split("actions/cache/save@")[1])
        self.assertIn("~/.cargo/git/db", before)
        self.assertIn("targets: ${{ matrix.target }}", before)
        build, archive = before.split("\n  binaries:")
        self.assertNotIn("secrets.", build)
        self.assertNotIn("rust-cache", before)
        triggers, jobs = build.split("\njobs:")
        self.assertNotIn("pull_request", triggers)
        installers, builds = jobs.split("\n  build:")
        self.assertNotIn("blacksmith-", installers + archive)
        self.assertIn("needs: [check, identity, build]", installers)
        self.assertIn("if: matrix.runner == 'windows-11-arm'", installers)
        self.assertIn("scripts/install_test.py CleanHost Resolution Replacement", installers)
        self.assertIn("name: unsigned-windows-arm64-desktop", installers)
        self.assertIn("./target/release/orbist.exe --version", installers)
        self.assertEqual(builds.count("blacksmith-"), 2)
        for route in (
            "linux, arch: x86_64, runner: ubuntu-24.04",
            "linux, arch: arm64, runner: ubuntu-24.04-arm",
            "macos, arch: arm64, runner: macos-15",
            "macos, arch: x86_64, target: x86_64-apple-darwin, runner: blacksmith-6vcpu-macos-15",
            "windows, arch: x86_64, runner: blacksmith-8vcpu-windows-2025",
            "windows, arch: arm64, target: aarch64-pc-windows-msvc, runner: windows-2025",
        ):
            self.assertIn("os: " + route + " }", builds)
        self.assertIn("export DEVELOPER_DIR=/Applications/Xcode_16.4.app/Contents/Developer", builds)
        self.assertIn("arch -x86_64 target/release/orbist --version", builds)
        self.assertIn("arch -x86_64 target/release/orbist-headless --headless --help", builds)
        self.assertIn("needs: [identity, installers, build]", archive)
        self.assertIn("pattern: unsigned-${{ matrix.os }}-${{ matrix.arch }}-*", archive)
        self.assertIn("needs.check.result == 'success'", archive)
        self.assertIn("needs.binaries.result == 'skipped' && !inputs.dry_run && needs.identity.outputs.signed == 'false'", archive)
        self.assertNotIn("contents: write", before)
        self.assertIn("contents: write", publish)
        self.assertIn("!inputs.dry_run && github.ref_type == 'tag'", publish)
        self.assertIn("--prerelease", publish)
        manifests = "update-manifest.json update-manifest.txt"
        self.assertIn("--out dist/update-manifest.json --sidecar-out dist/update-manifest.txt", before)
        self.assertIn(f"sha256sum orbist-* {manifests} > SHA256SUMS", before)
        self.assertIn(f"for file in ./*.tar.gz ./*.zip {manifests}; do", publish)
        self.assertIn(f"SHA256SUMS {manifests}", publish[publish.index("gh release create"):])
        verify = publish[publish.index("current=$(gh api"):publish.index("gh release create")]
        for sha, succeeds in [("reviewed", True), ("moved", False)]:
            result = subprocess.run(["bash", "-e", "-c", 'gh() { echo "$TAG_SHA"; }\n' + verify],
                                    env=dict(os.environ, GITHUB_SHA="reviewed", TAG_SHA=sha), capture_output=True)
            self.assertEqual(result.returncode == 0, succeeds)

    def verify_ci_lookup(self, script):
        run = dict(path=".github/workflows/ci.yml", event="push", head_branch="main",
                   head_sha="reviewed", head_repository={"full_name": "org/repo"},
                   status="completed", conclusion="success")
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "outputs"

            def lookup(runs, error=0):
                output.write_text("")
                env = dict(os.environ, GITHUB_SHA="reviewed", GITHUB_REPOSITORY="org/repo",
                           GITHUB_OUTPUT=str(output), RESPONSE=json.dumps({"workflow_runs": runs}),
                           ERROR=str(error))
                stub = 'gh() { echo "$RESPONSE"; return "$ERROR"; }\n'
                subprocess.run(["bash", "-eo", "pipefail", "-c", stub + dedent(script)],
                               env=env, capture_output=True, check=True)
                return output.read_text().strip()

            self.assertEqual(lookup([run]), "reuse=true")
            self.assertEqual(lookup([]), "")
            self.assertEqual(lookup([run], error=1), "")
            for field, value in dict(path="other.yml", event="workflow_dispatch", head_branch="other",
                                     head_sha="other", head_repository={"full_name": "fork/repo"},
                                     status="in_progress", conclusion="failure").items():
                with self.subTest(field=field):
                    self.assertEqual(lookup([{**run, field: value}, run]), "")

    def test_distribution(self):
        version = os.environ["VERSION"]
        manifest = json.loads((DIST / "update-manifest.json").read_text())
        self.assertEqual(manifest["version"], version)
        self.assertEqual(manifest["channel"], os.environ["CHANNEL"])
        self.assertTrue((DIST / "RELEASE_NOTES.md").read_text().strip())
        subprocess.run(["sha256sum", "--check", "SHA256SUMS"], check=True, cwd=DIST)
        with tarfile.open(DIST / f"orbist-{version}-source.tar.gz") as source:
            self.assertIn(f"orbist-{version}/Cargo.lock", source.getnames())

    def test_archives(self):
        manifest = json.loads((DIST / "update-manifest.json").read_text())
        targets = manifest["artifacts"]
        if os.environ["BINARIES"] != "success":
            self.assertEqual(targets, [])
            return
        from scripts.package_test import TARGETS
        self.assertCountEqual([(t["os"], t["arch"], t["kind"]) for t in targets], TARGETS)
        for target in targets:
            self.assertTrue(target["url"].startswith("https://"))
            archive = DIST / target["url"].split("/")[-1]
            target["url"] = archive.resolve().as_uri()
            self.assertEqual(hashlib.sha256(archive.read_bytes()).hexdigest(), target["sha256"])
            if target["os"] == "windows":
                with zipfile.ZipFile(archive) as package:
                    self.assertEqual(package.namelist(), ["orbist.exe"])
                    self.assertIsNone(package.testzip())
            else:
                with tarfile.open(archive, "r:gz") as package:
                    self.assertEqual(package.getnames(), ["orbist"])
                    self.assertTrue(package.getmember("orbist").isfile())

        with tempfile.TemporaryDirectory() as home:
            local = Path(home) / "manifest.json"
            local.write_text(json.dumps(manifest))
            subprocess.run(["sh", "packaging/install/install.sh", "--yes", "--headless",
                            "--channel", manifest["channel"], "--version", manifest["version"]],
                           env=dict(os.environ, HOME=home, ORBIST_MANIFEST_URL=local.as_uri()), check=True)
            binary = Path(home) / ".local/bin/orbist"
            libs = subprocess.check_output(["ldd", binary], text=True)
            self.assertNotRegex(libs, r"(?i)lib(x11|xcb|xkb|wayland)")
            help_text = subprocess.check_output([binary, "--headless", "--help"], text=True)
            self.assertIn("coordinator", help_text)
            unit = subprocess.check_output([binary, "--headless", "service-unit", "--platform",
                                            "linux", "coordinator"], text=True)
            self.assertIn('" "--headless" "coordinator"', unit)
