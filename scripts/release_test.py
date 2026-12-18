import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import unittest
import textwrap
import zipfile

DIST = Path("dist")


class ReleaseTest(unittest.TestCase):
    def test_identity(self):
        workflow = Path(".github/workflows/release.yml").read_text()
        identity = workflow.split("SIGNING: ${{ vars.DESKTOP_SIGNING }}\n        run: |\n")[1].split("      - name:")[0]
        nightly = "v2.0.0-nightly.20261217.1"
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "outputs"
            for ref, channel, dry, expected in [
                ("", "stable", True, "v0.0.0"),
                ("", "nightly", True, "v0.0.0-nightly.19700101.1"),
                ("", "stable", False, None),
                ("v2.0.0", "nightly", False, None),
                ("v2.0.0-alpha.1", "nightly", False, None),
                (nightly, "stable", False, None),
                (nightly, "nightly", False, nightly),
                ("v2.0.0", "stable", False, "v2.0.0"),
            ]:
                output.write_text("")
                result = subprocess.run(["bash", "-e", "-c", identity], capture_output=True,
                    env=dict(os.environ, GITHUB_OUTPUT=str(output), VERSION=ref,
                             CHANNEL=channel, DRY_RUN=str(dry).lower(), SIGNING="true"))
                self.assertEqual(result.returncode == 0, bool(expected), ref)
                if expected:
                    self.assertEqual(output.read_text().splitlines()[1:], [
                        f"version={expected}", f"channel={channel}", f"signed={str(not dry).lower()}"])
        before, publish = workflow.split("\n  publish:")
        identity, ci = before.split("\n  ci:")
        self.assertIn("if: inputs.tag != ''", identity)
        self.assertIn("RELEASE_SHA: ${{ steps.identity.outputs.sha }}", identity)
        if shutil.which("jq"):
            self.verify_ci_lookup(identity.split("id: main")[1].split("run: |")[1])
        self.assertIn("if: needs.identity.outputs.reuse != 'true'", ci)
        self.assertIn("uses: ./.github/workflows/ci.yml", ci)
        self.assertIn("release_sha: ${{ needs.identity.outputs.sha }}", ci)
        self.assertIn('run: test "${{ needs.ci.result }}" = success', ci)
        self.assertIn("uses: ./.github/actions/source", ci)
        for filename in ("ci.yml", "journeys.yml"):
            called = Path(".github/workflows", filename).read_text()
            self.assertEqual(called.count("uses: actions/checkout@"), called.count("ref: ${{ inputs.release_sha || github.sha }}"))
        source = Path(".github/actions/source/action.yml").read_text()
        self.assertIn("sha=$(git rev-parse HEAD)", source)
        self.assertIn("sha256sum --check SHA256SUMS", source)
        jobs, archive = before.split("\n  binaries:")
        installers, builds = jobs.split("\n  build:")
        self.assertNotIn("blacksmith-", installers + archive)
        self.assertIn("needs: [check, build]", installers)
        self.assertIn("if: matrix.runner == 'windows-11-arm'", installers)
        self.assertIn("scripts/install_test.py CleanHost Resolution Replacement", installers)
        self.assertIn("name: unsigned-windows-arm64-desktop", installers)
        self.assertIn("./target/release/orbist.exe --version", installers)
        self.assertEqual(builds.count("blacksmith-"), 2)
        for route in (
            "linux, arch: x86_64, runner: ubuntu-24.04",
            "linux, arch: arm64, runner: ubuntu-24.04-arm",
            "macos, arch: arm64, runner: macos-15",
            "macos, arch: x86_64, target: x86_64-apple-darwin, runner: macos-15, stable: blacksmith-6vcpu-macos-15",
            "windows, arch: x86_64, runner: windows-2025, stable: blacksmith-8vcpu-windows-2025",
            "windows, arch: arm64, target: aarch64-pc-windows-msvc, runner: windows-2025",
        ):
            self.assertIn("os: " + route + " }", builds)
        self.assertIn("export DEVELOPER_DIR=/Applications/Xcode_16.4.app/Contents/Developer", builds)
        self.assertIn("arch -x86_64 target/release/orbist --version", builds)
        self.assertIn("arch -x86_64 target/release/orbist-headless --headless --help", builds)
        self.assertIn("needs: [check, installers, build]", archive)
        self.assertIn("pattern: unsigned-${{ matrix.os }}-${{ matrix.arch }}-*", archive)
        self.assertIn("inputs.channel == 'stable' && matrix.stable || matrix.runner", builds)
        self.assertIn("uses: samypr100/setup-dev-drive@", builds)
        self.assertIn("CARGO_TARGET_DIR,{{ DEV_DRIVE }}/target", builds)
        self.assertNotIn("rust-lld", builds)
        self.assertIn("if: inputs.dry_run && matrix.os == 'linux'", builds)
        self.assertIn("if: inputs.dry_run && github.ref == 'refs/heads/main'", builds)
        self.assertIn("if: inputs.dry_run\n        id: downloads", builds)
        self.assertIn("actions/rust-toolchain\n        if: inputs.dry_run", builds)
        self.assertIn("docker build --pull --no-cache", builds)
        self.assertEqual(before.count("ref: ${{ needs.check.outputs.sha }}"), 5)
        self.assertIn("cache-disabled: true", archive)
        linux = builds.split("Build against glibc 2.31")[1].split("\n      - ")[0]
        native = builds.split("Build macOS and Windows binaries")[1].split("\n      - ")[0]
        for step in (linux, native):
            self.assertIn("bash scripts/release-oidc", step.split("cargo build")[0])
            self.assertIn("PREVIEW: ${{ inputs.dry_run }}", step)
            for provider in ("GITHUB", "GOOGLE"):
                for suffix, source in (("ID", "vars"), ("SECRET", "secrets")):
                    name = f"ORBIST_{provider}_CLIENT_{suffix}"
                    binding = name + ": ${{ " + source + "." + name + " }}"
                    self.assertIn(binding, step.split("run: |")[0])
                    self.assertEqual(workflow.count(binding), 2)
                    self.assertIn("-e " + name, linux)
        self.assertEqual(jobs.count("secrets."), 4)
        self.assertNotIn("contents: write", before)
        self.assertIn("contents: write", publish)
        self.assertIn("!inputs.dry_run && inputs.tag != ''", publish)
        self.assertIn("--prerelease", publish)
        self.assertIn("--latest", publish)
        self.assertIn("release-entries.json", publish)
        self.assertIn("uses: ./.github/workflows/pages.yml", publish)
        manifests = "update-manifest.json update-manifest.txt"
        self.assertIn("--out dist/update-manifest.json --sidecar-out dist/update-manifest.txt", before)
        self.assertIn(f"sha256sum orbist-* {manifests} > SHA256SUMS", before)
        self.assertIn("assets=(./*.tar.gz ./*.zip ./*.deb ./*.dmg ./*.exe ./*.apk)", publish)
        self.assertIn('for file in "${assets[@]}" ' + manifests + '; do', publish)
        self.assertIn('"${assets[@]}" SHA256SUMS', publish[publish.index("gh release create"):])
        self.assertIn("inputs.channel == 'stable' && 'release' || 'nightly'", publish)
        self.assertIn("**Unsigned build**", before)
        self.assertIn('apk="dist/orbist-$VERSION-android.apk"', before)
        self.assertIn('"$signer" verify "$apk"', before)
        self.assertIn(f"SHA256SUMS {manifests}", publish[publish.index("gh release create"):])
        verify = publish[publish.index("current=$(gh api"):publish.index("gh release create")]
        for sha, succeeds in [("reviewed", True), ("moved", False)]:
            result = subprocess.run(["bash", "-e", "-c", 'gh() { echo "$TAG_SHA"; }\n' + verify],
                                    env=dict(os.environ, RELEASE_SHA="reviewed", TAG_SHA=sha), capture_output=True)
            self.assertEqual(result.returncode == 0, succeeds)

    def verify_ci_lookup(self, script):
        run = dict(path=".github/workflows/ci.yml", event="push", head_branch="main",
                   head_sha="reviewed", head_repository={"full_name": "org/repo"},
                   status="completed", conclusion="success")
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "outputs"

            def lookup(runs, error=0):
                output.write_text("")
                env = dict(os.environ, GITHUB_SHA="caller", RELEASE_SHA="reviewed", GITHUB_REPOSITORY="org/repo",
                           GITHUB_OUTPUT=str(output), RESPONSE=json.dumps({"workflow_runs": runs}),
                           ERROR=str(error))
                stub = 'gh() { [[ $* == *head_sha=reviewed* ]] || return 1; echo "$RESPONSE"; return "$ERROR"; }\n'
                subprocess.run(["bash", "-eo", "pipefail", "-c", stub + textwrap.dedent(script)],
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

    def test_nightly_gate(self):
        workflow = Path(".github/workflows/nightly.yml").read_text()
        gate = workflow.split("        run: |\n")[1].split("\n  release:")[0]
        mocks = """
          gh() {
            case "$*" in
              */commits/main*) echo "$HEAD_SHA" ;;
              *ci.yml/runs*head_sha=reviewed*) echo "$CI_RESULT" ;;
              *POST*refs/tags/v1.0.0-nightly.20261217.1*sha=reviewed) echo created ;;
              *) exit 1 ;;
            esac
          }
          git() { echo "$EXISTING"; }
          python3() { echo v1.0.0-nightly.20261217.1; }
        """
        for head, existing, ci, allowed in [
            ("reviewed", "", "success", True),
            ("reviewed", "tagged", "success", False),
            ("moved", "", "success", False),
            ("reviewed", "", "failure", False),
            ("reviewed", "", "", False),
        ]:
            result = subprocess.run(["bash", "-e", "-c", mocks + gate], text=True, capture_output=True,
                                    env=dict(os.environ, GITHUB_OUTPUT=os.devnull, GITHUB_SHA="reviewed",
                                             HEAD_SHA=head, EXISTING=existing, CI_RESULT=ci))
            self.assertEqual("created" in result.stdout, allowed, result)
            self.assertEqual(result.returncode == 0, ci == "success", result)

    def test_release_oidc(self):
        names = [f"ORBIST_{provider}_CLIENT_{suffix}" for provider in ("GITHUB", "GOOGLE")
                 for suffix in ("ID", "SECRET")]
        for preview, absent in (("true", names), ("false", names), ("false", names[:1]), ("false", [])):
            env = {key: "placeholder" for key in names}
            env.update({key: "  " if i == 0 else "" for i, key in enumerate(absent)})
            result = subprocess.run(["bash", "scripts/release-oidc"], text=True, capture_output=True,
                                    env=dict(env, PREVIEW=preview))
            self.assertEqual(result.returncode, int(preview == "false" and bool(absent)))
            self.assertNotIn("placeholder", result.stdout + result.stderr)
            for name in names:
                self.assertEqual(name in result.stderr, preview == "false" and name in absent)

    def test_stamp(self):
        workflow = Path(".github/workflows/release.yml").read_text()
        stamp = workflow.split("<<'PYTHON'\n")[1].split("          PYTHON")[0]
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for path in [Path("Cargo.lock"), *Path("crates").glob("*/Cargo.toml")]:
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_bytes(path.read_bytes())
            value = "1.2.3-nightly.20261217.1"
            subprocess.run(["python3", "-c", textwrap.dedent(stamp), value], cwd=root, check=True)
            for crate in ("desktop", "headless"):
                self.assertIn(f'version = "{value}"', (root / f"crates/{crate}/Cargo.toml").read_text())
                self.assertIn(f'name = "orbist-{crate}"\nversion = "{value}"', (root / "Cargo.lock").read_text())

    @unittest.skipUnless(os.getenv("ORBIST_RELEASE") == "1", "requires assembled distribution")
    def test_distribution(self):
        version = os.environ["VERSION"]
        manifest = json.loads((DIST / "update-manifest.json").read_text())
        self.assertEqual(manifest["version"], version)
        self.assertEqual(manifest["channel"], os.environ["CHANNEL"])
        self.assertTrue((DIST / "RELEASE_NOTES.md").read_text().strip())
        subprocess.run(["sha256sum", "--check", "SHA256SUMS"], check=True, cwd=DIST)
        with tarfile.open(DIST / f"orbist-{version}-source.tar.gz") as source:
            self.assertIn(f"orbist-{version}/Cargo.lock", source.getnames())

    @unittest.skipUnless(os.getenv("ORBIST_RELEASE") == "1", "requires assembled distribution")
    def test_archives(self):
        manifest = json.loads((DIST / "update-manifest.json").read_text())
        targets = manifest["artifacts"]
        sums = (DIST / "SHA256SUMS").read_text().splitlines()
        for system, extension in (("linux", "deb"), ("macos", "dmg"), ("windows", "exe")):
            for arch in ("x86_64", "arm64"):
                name = f"orbist-{manifest['version']}-{system}-{arch}.{extension}"
                self.assertGreater((DIST / name).stat().st_size, 0)
                self.assertTrue(any(line.endswith("  " + name) for line in sums))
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


if __name__ == "__main__":
    unittest.main()
