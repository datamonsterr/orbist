import hashlib
import json
import os
from pathlib import Path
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
