#!/usr/bin/env python3
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile

SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parent
TARGETS = {(system, arch, kind) for system in ("linux", "macos", "windows")
           for arch in ("x86_64", "arm64") for kind in ("desktop", "headless")
           if system != "windows" or kind == "desktop"}
FAKE_SIGNER = "#!/bin/sh\nprintf ' signed-with-a-fake-key' >> \"$1\"\n"


def run(*arguments, env=None):
    return subprocess.run(
        [sys.executable, str(SCRIPTS / "package.py"), *map(str, arguments)],
        env={"PATH": os.environ["PATH"], **(env or {})},
        capture_output=True,
        text=True,
        timeout=60,
    )


class PackageTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.binary = self.root / "built"
        self.binary.write_bytes(b"#!/bin/sh\necho orbist\n")

    def archive(self, system, arch, version="v1.2.3", out="dist", kind="desktop"):
        result = run(
            "archive", "--kind", kind, "--os", system, "--arch", arch, "--version", version,
            "--binary", self.binary, "--out", self.root / out,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return Path(result.stdout.strip())

    @unittest.skipUnless(shutil.which("dpkg-deb") and shutil.which("dpkg"), "requires dpkg")
    def test_debian_installers(self):
        for tag, version, arch, cpu in (
            ("v1.2.3", "1.2.3", "x86_64", "amd64"),
            ("v1.2.3-nightly.20261217.12", "1.2.3~nightly.20261217.12", "arm64", "arm64"),
        ):
            result = run("installer", "--os", "linux", "--arch", arch, "--version", tag,
                         "--binary", self.binary, "--out", self.root)
            self.assertEqual(result.returncode, 0, result.stderr)
            deb = self.root / f"orbist-{tag}-linux-{arch}.deb"
            info = subprocess.check_output(["dpkg-deb", "--info", deb], text=True)
            self.assertIn(f"Version: {version}\n", info)
            self.assertIn(f"Architecture: {cpu}\n", info)
            files = subprocess.check_output(["dpkg", "-c", deb], text=True)
            self.assertRegex(files, r"-rwxr-xr-x root/root .* ./usr/bin/orbist")
            self.assertIn("usr/share/applications/orbist.desktop", files)
            self.assertIn("usr/share/icons/hicolor/scalable/apps/orbist.svg", files)

    def test_prerelease_archives(self):
        for tag in ("v1.2.3-nightly.20261217.12", "v1.2.3-alpha.1"):
            self.assertIn(tag, self.archive("linux", "arm64", tag).name)

    def test_an_archive_holds_one_executable_and_is_reproducible(self):
        first = self.archive("linux", "x86_64")
        os.utime(self.binary, (1, 1))
        second = self.archive("linux", "x86_64", out="again")
        self.assertEqual(first.name, "orbist-v1.2.3-linux-x86_64.tar.gz")
        self.assertEqual(first.read_bytes(), second.read_bytes())
        with tarfile.open(first) as made:
            entry, = made.getmembers()
            self.assertEqual((entry.name, entry.mode, entry.isfile()), ("orbist", 0o755, True))
        with zipfile.ZipFile(self.archive("windows", "arm64")) as made:
            self.assertEqual(made.namelist(), ["orbist.exe"])

    def test_signing_without_the_secrets_names_every_missing_one(self):
        for system, names in (
            ("macos", ["MACOS_SIGN_IDENTITY", "APPLE_API_KEY_PATH", "APPLE_API_KEY_ID", "APPLE_API_ISSUER_ID"]),
            ("windows", ["WINDOWS_CERTIFICATE_PATH", "WINDOWS_CERTIFICATE_PASSWORD"]),
        ):
            result = run("sign", "--os", system, "--version", "v1.2.3", "--binary", self.binary)
            self.assertNotEqual(result.returncode, 0)
            for name in names:
                self.assertIn(name, result.stderr)
        self.assertEqual(run("sign", "--os", "linux", "--version", "v1.2.3", "--binary", self.binary).returncode, 0)

    @unittest.skipUnless(os.name == "posix", "fake signer is a shell script")
    def test_the_fake_signer_only_signs_the_preview_version(self):
        signer = self.root / "signer"
        signer.write_text(FAKE_SIGNER)
        signer.chmod(0o755)
        real = run("sign", "--os", "macos", "--version", "v1.2.3", "--binary", self.binary, "--test-signer", signer)
        self.assertNotEqual(real.returncode, 0)
        self.assertNotIn(b"fake", self.binary.read_bytes())
        preview = run("sign", "--os", "macos", "--version", "v0.0.0", "--binary", self.binary, "--test-signer", signer)
        self.assertEqual(preview.returncode, 0, preview.stderr)
        self.assertTrue(self.binary.read_bytes().endswith(b"signed-with-a-fake-key"))

    def test_digests_cover_every_target_and_feed_the_manifest(self):
        base = "https://example.com/releases/download/v1.2.3"
        artifacts = self.root / "artifacts.json"
        self.archive("linux", "x86_64")
        partial = run("artifacts", "--dir", self.root / "dist", "--version", "v1.2.3", "--base-url", base, "--out", artifacts)
        self.assertNotEqual(partial.returncode, 0)
        self.assertIn("windows", partial.stderr)
        for system, arch, kind in TARGETS:
            self.archive(system, arch, kind=kind)
        for name in ("linux-x86_64.deb", "macos-arm64.dmg", "windows-arm64.exe", "android.apk"):
            (self.root / "dist" / f"orbist-v1.2.3-{name}").touch()
        done = run("artifacts", "--dir", self.root / "dist", "--version", "v1.2.3", "--base-url", base, "--out", artifacts)
        self.assertEqual(done.returncode, 0, done.stderr)
        listed = json.loads(artifacts.read_text())
        self.assertEqual({(item["os"], item["arch"], item["kind"]) for item in listed}, TARGETS)
        self.assertEqual(len({item["url"] for item in listed}), len(TARGETS))
        for item in listed:
            self.assertTrue(item["url"].endswith((".zip", ".tar.gz")))
            made = self.root / "dist" / item["url"].removeprefix(base + "/")
            self.assertEqual(item["sha256"], hashlib.sha256(made.read_bytes()).hexdigest())
        manifest = subprocess.run(
            [sys.executable, str(SCRIPTS / "release-notes.py"), "manifest", "--version", "v1.2.3",
             "--channel", "stable", "--artifacts-json", str(artifacts)],
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(manifest.returncode, 0, manifest.stderr)

    @unittest.skipUnless(platform.system() in ("Linux", "Darwin"), "shell installer")
    def test_the_installer_installs_a_packaged_archive(self):
        system = {"Linux": "linux", "Darwin": "macos"}[platform.system()]
        arch = {"x86_64": "x86_64", "amd64": "x86_64"}.get(platform.machine().lower(), "arm64")
        made = self.archive(system, arch)
        manifest = self.root / "update-manifest.json"
        manifest.write_text(json.dumps({
            "schemaVersion": 1, "channel": "stable", "version": "v1.2.3",
            "artifacts": [{"os": system, "arch": arch, "url": made.as_uri(),
                           "sha256": hashlib.sha256(made.read_bytes()).hexdigest()}],
        }))
        installed = subprocess.run(
            ["sh", str(ROOT / "packaging/install/install.sh"), "--prefix", str(self.root / "prefix"), "--yes"],
            env={**os.environ, "ORBIST_MANIFEST_URL": manifest.as_uri(), "XDG_DATA_HOME": str(self.root / "share")},
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(installed.returncode, 0, installed.stderr)
        self.assertEqual((self.root / "prefix/bin/orbist").read_bytes(), self.binary.read_bytes())


if __name__ == "__main__":
    unittest.main()
