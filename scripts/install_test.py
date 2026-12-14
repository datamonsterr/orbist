#!/usr/bin/env python3
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import subprocess
import tarfile
import tempfile
import unittest

INSTALLER = Path(__file__).resolve().parent.parent / "packaging/install/install.sh"
SYSTEMS = {"Linux": "linux", "Darwin": "macos"}
MACHINES = {"x86_64": "x86_64", "amd64": "x86_64", "aarch64": "arm64", "arm64": "arm64"}


def archive(path, entries):
    with tarfile.open(path, "w:gz") as made:
        for name, body in entries:
            info = tarfile.TarInfo(name)
            info.size = len(body)
            made.addfile(info, io.BytesIO(body))


@unittest.skipUnless(platform.system() in SYSTEMS, "shell installer")
class InstallTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.prefix = self.root / "prefix"
        self.target = self.prefix / "bin/orbist"

    def release(self, entries=(("orbist", b"new build"),), digest=None, version="v1.2.3"):
        artifact = self.root / "orbist.tar.gz"
        archive(artifact, entries)
        manifest = self.root / "update-manifest.json"
        manifest.write_text(json.dumps({
            "schemaVersion": 1,
            "channel": "stable",
            "version": version,
            "artifacts": [{
                "os": SYSTEMS[platform.system()],
                "arch": MACHINES[platform.machine().lower()],
                "url": artifact.as_uri(),
                "sha256": digest or hashlib.sha256(artifact.read_bytes()).hexdigest(),
            }],
        }))
        return manifest.as_uri()

    def install(self, manifest, *arguments):
        return subprocess.run(
            ["sh", str(INSTALLER), "--prefix", str(self.prefix), *arguments],
            env={**os.environ, "ORBIST_MANIFEST_URL": manifest},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            start_new_session=True,
            timeout=60,
        )

    def working_copy(self):
        self.target.parent.mkdir(parents=True)
        self.target.write_bytes(b"old build")

    def assert_kept(self, result):
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertEqual(self.target.read_bytes(), b"old build")
        self.assertEqual(os.listdir(self.target.parent), ["orbist"])

    def test_dry_run_and_missing_consent_leave_disk_intact(self):
        manifest = self.release()
        self.assertEqual(self.install(manifest, "--dry-run").returncode, 0)
        self.assertNotEqual(self.install(manifest).returncode, 0)
        self.assertFalse(self.prefix.exists())

    def test_consented_install_places_one_executable(self):
        result = self.install(self.release(), "--yes")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.target.read_bytes(), b"new build")
        self.assertTrue(os.access(self.target, os.X_OK))

    def test_tampered_digest_and_truncated_download_keep_the_working_copy(self):
        self.working_copy()
        self.assert_kept(self.install(self.release(digest="0" * 64), "--yes"))
        manifest = self.release()
        artifact = self.root / "orbist.tar.gz"
        artifact.write_bytes(artifact.read_bytes()[:20])
        self.assert_kept(self.install(manifest, "--yes"))

    def test_escaping_entries_write_nothing_outside(self):
        result = self.install(
            self.release(entries=(("../escaped", b"no"), ("orbist", b"new build"))), "--yes"
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(os.listdir(self.target.parent), ["orbist"])
        self.assertEqual(list(self.root.rglob("escaped")), [])

    def test_two_named_executables_are_refused(self):
        self.working_copy()
        self.assert_kept(self.install(
            self.release(entries=(("orbist", b"one"), ("other/orbist", b"two"))), "--yes"
        ))

    def test_a_pinned_version_must_match_the_manifest(self):
        self.working_copy()
        self.assert_kept(self.install(self.release(), "--yes", "--version", "v1.2.4"))

    def test_racing_installers_leave_one_complete_binary(self):
        manifest = self.release(entries=(("orbist", b"new build" * 100_000),))
        command = ["sh", str(INSTALLER), "--prefix", str(self.prefix), "--yes"]
        racers = [
            subprocess.Popen(
                command,
                env={**os.environ, "ORBIST_MANIFEST_URL": manifest},
                stdout=subprocess.DEVNULL,
            )
            for _ in range(3)
        ]
        self.assertEqual([racer.wait(timeout=60) for racer in racers], [0, 0, 0])
        self.assertEqual(self.target.read_bytes(), b"new build" * 100_000)
        self.assertEqual(os.listdir(self.target.parent), ["orbist"])


if __name__ == "__main__":
    unittest.main()
