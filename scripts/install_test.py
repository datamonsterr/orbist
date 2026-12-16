#!/usr/bin/env python3
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import unittest
import zipfile

WINDOWS = os.name == "nt"
NAME = "orbist.exe" if WINDOWS else "orbist"
INSTALLER = Path(__file__).resolve().parents[1] / "packaging/install" / (
    "install.ps1" if WINDOWS else "install.sh"
)
SYSTEMS = {"Linux": "linux", "Darwin": "macos", "Windows": "windows"}
MACHINES = {"x86_64": "x86_64", "amd64": "x86_64", "aarch64": "arm64", "arm64": "arm64"}
POWERSHELL = ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass"]


def archive(path, entries):
    if WINDOWS:
        with zipfile.ZipFile(path, "w") as made:
            for name, body in entries:
                made.writestr(name, body)
    else:
        with tarfile.open(path, "w:gz") as made:
            for name, body in entries:
                info = tarfile.TarInfo(name)
                info.size = len(body)
                made.addfile(info, io.BytesIO(body))


class Installer(unittest.TestCase):
    def setUp(self):
        if platform.system() == "Darwin":
            import faulthandler
            # Bound hangs outside subprocess timeouts, including test cleanup.
            faulthandler.dump_traceback_later(240, exit=True)
            self.addCleanup(faulthandler.cancel_dump_traceback_later)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.prefix = self.root / "selected prefix"
        self.target = self.prefix / "bin" / NAME
        self.env = dict(os.environ, HOME=str(self.root), LOCALAPPDATA=str(self.root))
        self.env.pop("ORBIST_MANIFEST_URL", None)
        self.env.pop("ORBIST_INSTALL_ARCH", None)
        if WINDOWS:
            # Let powershell.exe build its default module path even when launched from pwsh.
            self.env.pop("PSMODULEPATH", None)

    def release(self, body=b"new build", version="v1.2.3", channel="stable", extra=(), name=NAME):
        self.artifact = self.root / ("orbist.zip" if WINDOWS else "orbist.tar.gz")
        archive(self.artifact, [(name, body), *extra])
        cpu = os.environ.get("PROCESSOR_ARCHITEW6432") or platform.machine()
        return {
            "schemaVersion": 1,
            "channel": channel,
            "version": version,
            "artifacts": [{
                "os": SYSTEMS[platform.system()],
                "arch": MACHINES[cpu.lower()],
                "url": self.artifact.as_uri(),
                "sha256": hashlib.sha256(self.artifact.read_bytes()).hexdigest(),
            }],
        }

    def both_builds(self, body=b"new build"):
        data = self.release(body)
        if not WINDOWS:
            path = self.root / "headless.tar.gz"
            archive(path, [(NAME, body + b"# headless")])
            data["artifacts"].append(dict(data["artifacts"][0], kind="headless", url=path.as_uri(),
                                          sha256=hashlib.sha256(path.read_bytes()).hexdigest()))
        return self.manifest(data)

    def manifest(self, data, path="trusted.json"):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(json.dumps(data))
        return file.as_uri()

    def command(self, *args, manifest=None, default=False):
        if not default:
            args = ("--prefix", str(self.prefix), *args)
        env = self.env.copy()
        if manifest:
            env["ORBIST_MANIFEST_URL"] = manifest
        if WINDOWS:
            options = ["-" + a[2:].replace("-", "") if a.startswith("--") else a for a in args]
            cmd = [*POWERSHELL, "-File", INSTALLER, *options]
        else:
            cmd = [shutil.which("sh"), INSTALLER, *args]
        return dict(args=cmd, env=env, cwd=self.root, start_new_session=not WINDOWS)

    def install(self, *args, **kwargs):
        return subprocess.run(
            **self.command(*args, **kwargs), stdin=subprocess.DEVNULL,
            capture_output=True, text=True, timeout=60,
        )

    def installed(self, result, body=b"new build", target=None):
        self.assertEqual(result.returncode, 0, result)
        target = target or self.target
        self.assertEqual(target.read_bytes(), body)
        self.assertEqual(list(target.parent.iterdir()), [target])


class CleanHost(Installer):
    def test_consent(self):
        manifest = self.manifest(self.release())
        dry = self.install("--dry-run", "--headless", manifest=manifest)
        self.assertEqual(dry.returncode, 0, dry)
        self.assertIn("Dry run", dry.stdout)
        self.assertFalse(self.prefix.exists())
        command = self.command(manifest=manifest)
        if WINDOWS:
            declined = subprocess.run(**command, input="n\n", capture_output=True, text=True, timeout=60)
        else:
            import pty
            import termios

            master, slave = pty.openpty()
            self.addCleanup(os.close, slave)
            self.addCleanup(os.close, master)
            # Darwin can block draining unread echo while the child exits.
            attrs = termios.tcgetattr(slave)
            attrs[3] &= ~(termios.ECHO | termios.ECHONL)
            termios.tcsetattr(slave, termios.TCSANOW, attrs)
            os.write(master, b"n\n")
            declined = subprocess.run(**command, stdin=slave, capture_output=True, text=True, timeout=60)
            self.assertIn("Install or replace Orbist?", declined.stdout)
        self.assertNotEqual(declined.returncode, 0, declined)
        self.assertIn("Cancelled", declined.stderr)
        self.assertFalse(self.prefix.exists())

    def test_one_line_install(self):
        env = dict(self.env, ORBIST_MANIFEST_URL=self.both_builds())
        if WINDOWS:
            env["INSTALLER"] = str(INSTALLER)
            command = [*POWERSHELL, "-Command", "Get-Content -Raw -LiteralPath $env:INSTALLER | iex"]
            result = subprocess.run(command, env=env, input="yes\n", capture_output=True, text=True, timeout=60)
            self.installed(result, target=self.root / "Orbist/bin/orbist.exe")
        else:
            script = subprocess.check_output(["curl", "-fsSL", INSTALLER.as_uri()], timeout=10)
            for mode in [[], ["--headless"]]:
                result = subprocess.run(
                    ["sh", "-s", "--", "--yes", *mode], env=env, input=script.decode(),
                    capture_output=True, text=True, timeout=60, start_new_session=True,
                )
                self.installed(result, b"new build# headless" if mode else b"new build", self.root / ".local/bin/orbist")
                self.assertEqual("--headless" in result.stdout, bool(mode))
            refused = subprocess.run(
                ["sh"], env=env, input=script.decode(), capture_output=True, text=True,
                timeout=60, start_new_session=True,
            )
            self.assertNotEqual(refused.returncode, 0, refused)
            self.assertIn("--yes", refused.stderr)

    def test_missing_prerequisite(self):
        if WINDOWS:
            self.env["ORBIST_INSTALL_ARCH"] = "x86"
            cases = [("", "Requires Windows")]
        else:
            for tool in ("uname", "sed", "tr"):
                (self.root / tool).symlink_to(shutil.which(tool))
            self.env["PATH"] = str(self.root)
            release = self.root / "os-release"
            self.env["ORBIST_OS_RELEASE"] = str(release)
            cases = [
                ("ID=debian", "sudo apt-get install -y python3"),
                ('ID=rocky\nID_LIKE="rhel fedora"', "sudo dnf install -y python3"),
                ("ID=alpine", "sudo apk add python3"),
                ("ID=arch", "sudo pacman -S --needed python"),
                ("ID=unknown", "Use your package manager"),
            ]
            if platform.system() == "Darwin":
                cases = [("ID=debian", "brew install python")]
        manifest = self.manifest(self.release())
        for content, expected in cases:
            with self.subTest(content=content):
                if not WINDOWS:
                    release.write_text(content + "\n")
                result = self.install("--yes", manifest=manifest)
                self.assertNotEqual(result.returncode, 0, result)
                self.assertIn(expected, result.stderr)
                if not WINDOWS:
                    self.assertIn("Install Python 3", result.stderr)
                    self.assertIn("Then rerun the installer.", result.stderr)
                    if content == "ID=debian" and platform.system() == "Linux":
                        self.assertIn("Debian", result.stderr)
                    if content == "ID=unknown":
                        self.assertNotRegex(result.stderr, "sudo|brew")
                self.assertFalse(self.prefix.exists())

    @unittest.skipIf(WINDOWS, "shell installer")
    def test_headless_never_falls_back_to_desktop(self):
        result = self.install("--yes", "--headless", manifest=self.manifest(self.release()))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("matching artifact for headless", result.stderr)
        self.assertFalse(self.target.exists())

    @unittest.skipIf(WINDOWS, "shell installer")
    def test_progress_bar_on_tty(self):
        import pty
        import select

        manifest = self.manifest(self.release(b"x" * 1024 * 1024))
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        proc = subprocess.Popen(
            **self.command("--yes", manifest=manifest),
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=slave,
        )
        os.close(slave)
        chunks = []
        while True:
            ready, _, _ = select.select([master], [], [], 5.0)
            if not ready:
                break
            try:
                data = os.read(master, 4096)
            except OSError:
                break
            if not data:
                break
            chunks.append(data)
        stdout = proc.communicate(timeout=60)[0].decode()
        stderr = b"".join(chunks).decode(errors="replace")
        self.assertEqual(proc.returncode, 0, stderr)
        self.assertEqual(self.target.read_bytes(), b"x" * 1024 * 1024)
        self.assertIn("#", stderr)
        self.assertIn("%", stderr)
        self.assertIn(f"Downloading {self.artifact.as_uri()}\n", stdout)
        self.assertIn("Verifying SHA256\n", stdout)
        self.assertIn(f"Installed {self.target} (1.0 MB)\n", stdout)

    @unittest.skipIf(WINDOWS, "shell installer")
    def test_non_tty_phase_lines_without_progress_bar(self):
        manifest = self.manifest(self.release())
        result = self.install("--yes", manifest=manifest)
        self.installed(result)
        self.assertIn(f"Downloading {self.artifact.as_uri()}\n", result.stdout)
        self.assertIn("Verifying SHA256\n", result.stdout)
        self.assertIn(f"Installed {self.target} (0.0 MB)\n", result.stdout)
        self.assertEqual(result.stderr, "")
        self.assertNotIn("\r", result.stdout)
        self.assertNotIn("\r", result.stderr)

    def test_default_and_selected_prefix(self):
        if WINDOWS:
            body = (Path(os.environ["SystemRoot"]) / "System32/hostname.exe").read_bytes()
        else:
            body = b"#!/bin/sh\necho orbist\n"
        manifest = self.both_builds(body)
        default = self.root / ("Orbist" if WINDOWS else ".local") / "bin" / NAME
        desktop = self.install("--yes", manifest=manifest, default=True)
        self.installed(desktop, body, default)
        self.assertNotIn("--headless", desktop.stdout)
        headless = self.install("--yes", "--headless", manifest=manifest)
        self.installed(headless, body if WINDOWS else body + b"# headless")
        for result, target in [(desktop, default), (headless, self.target)]:
            self.assertIn("PATH", result.stdout)
            self.assertIn(str(target.parent), result.stdout)
            env = dict(self.env, PATH=str(target.parent))
            subprocess.run(["cmd.exe", "/c", "orbist"] if WINDOWS else ["orbist"],
                           env=env, cwd=self.root, check=True, capture_output=True, timeout=10)
        self.assertIn(f"'{self.target}' --headless coordinator", headless.stdout)
        self.assertIn(f"'{self.target}' --headless worker --join-file <PAIRING_TOKEN_FILE>", headless.stdout)
        self.assertIn("pair separately", headless.stdout.lower())
        if platform.system() == "Linux":
            self.assertIn(f"systemd-run --user --unit=orbist '{self.target}' --headless coordinator", headless.stdout)
            self.assertIn("systemctl --user status orbist.service", headless.stdout)


class Resolution(Installer):
    def test_release_routes(self):
        root = self.root.as_uri() + "/releases/"
        dry = self.install("--dry-run")
        self.assertEqual(dry.returncode, 0, dry)
        self.assertIn("https://github.com/datamonsterr/orbist/releases/latest/download/update-manifest.json", dry.stdout)
        mirror = os.environ.get("ORBIST_INSTALLER_MIRROR")
        for version, channel in [("", "stable"), ("v1.2.3", "stable"), ("v1.3.0-alpha.1", "alpha")]:
            route = f"download/{version}" if version else "latest/download"
            path = f"{route}/update-manifest.json"
            options = ["--channel", channel]
            if version:
                options += ["--version", version]
            data = self.release(route.encode(), version or "v2.0.0", channel)
            data["artifacts"].insert(0, {"os": "other", "arch": "other"})
            url = self.manifest(data, "releases/" + path)
            result = self.install("--yes", "--base-url", root, *options)
            self.installed(result, route.encode())
            self.assertIn("Manifest: " + url, result.stdout)
            if mirror:
                self.assertTrue(mirror.startswith("https://"))
                self.target.unlink()
                live = self.install("--yes", "--base-url", mirror, *options)
                self.assertEqual(live.returncode, 0, live)
                self.assertIn(f"Manifest: {mirror.rstrip('/')}/{path}", live.stdout)
                self.assertGreater(self.target.stat().st_size, 0)

    def test_exact_override_and_refusals(self):
        data = self.release()
        result = self.install("--yes", "--base-url", self.root.as_uri(), manifest=self.manifest(data))
        self.installed(result)
        self.target.unlink()
        for artifacts, args, reason in [
            ([], [], "exactly one matching artifact"),
            ([dict(data["artifacts"][0], arch="other")], [], "exactly one matching artifact"),
            (data["artifacts"], ["--version", "v1.2.4"], "schema, channel or version"),
            (data["artifacts"], ["--channel", "alpha", "--version", "v1.2.3"], "schema, channel or version"),
        ]:
            result = self.install("--yes", *args, manifest=self.manifest(dict(data, artifacts=artifacts)))
            self.assertNotEqual(result.returncode, 0, result)
            self.assertIn(reason, result.stderr)
            self.assertFalse(self.target.exists())


class Replacement(Installer):
    def setUp(self):
        super().setUp()
        self.target.parent.mkdir(parents=True)
        self.target.write_bytes(b"old build")

    def assert_kept(self, result):
        self.assertNotEqual(result.returncode, 0, result)
        self.assertEqual(self.target.read_bytes(), b"old build")
        self.assertEqual(list(self.target.parent.iterdir()), [self.target])

    def test_checksum_precedes_extraction(self):
        for size in [None, 20]:
            manifest = self.manifest(self.release())
            content = self.artifact.read_bytes()
            self.artifact.write_bytes(content[:size] if size else content + b"tampered")
            result = self.install("--yes", manifest=manifest)
            self.assert_kept(result)
            self.assertIn("SHA256 mismatch", result.stderr)

    def test_archive_entries(self):
        for name, extra in [(NAME, [("extra", b"no")]), (NAME, [("../escaped", b"no")]),
                            (NAME, [("other/" + NAME, b"two")]), ("../" + NAME, [])]:
            with self.subTest(name=name, extra=extra):
                manifest = self.manifest(self.release(name=name, extra=extra))
                self.assert_kept(self.install("--yes", manifest=manifest))
                self.assertFalse(list(self.root.rglob("escaped")))
                self.assertEqual(list(self.root.rglob(NAME)), [self.target])

    def test_interrupted_replacement(self):
        manifest = self.manifest(self.release())
        if WINDOWS:
            with self.target.open("rb"):
                result = self.install("--yes", manifest=manifest)
            self.assertIn("Replace", result.stderr)
        else:
            interrupt = self.root / "mv"
            interrupt.write_text('#!/bin/sh\ntouch interrupted\nkill -TERM "$PPID"\nexit 1\n')
            interrupt.chmod(0o755)
            self.env["PATH"] = str(self.root) + os.pathsep + self.env["PATH"]
            result = self.install("--yes", manifest=manifest)
            self.assertTrue((self.root / "interrupted").exists())
        self.assert_kept(result)

    def test_racing_first_install(self):
        self.target.unlink()
        self.assert_racing_installers()

    def test_racing_installers(self):
        self.assert_racing_installers()

    def assert_racing_installers(self):
        bodies = [bytes([i]) * 1_000_000 for i in range(1, 4)]
        commands = []
        for i, body in enumerate(bodies):
            data = self.release(body)
            path = self.artifact.rename(self.root / f"archive-{i}")
            data["artifacts"][0]["url"] = path.as_uri()
            commands.append(self.command("--yes", manifest=self.manifest(data, f"{i}.json")))
        racers = [subprocess.Popen(**command, stdout=subprocess.DEVNULL) for command in commands]
        self.assertEqual([racer.wait(timeout=60) for racer in racers], [0, 0, 0])
        self.assertTrue(self.target.read_bytes() in bodies)
        self.assertEqual(list(self.target.parent.iterdir()), [self.target])


if __name__ == "__main__":
    unittest.main(verbosity=2 if platform.system() == "Darwin" else 1)
