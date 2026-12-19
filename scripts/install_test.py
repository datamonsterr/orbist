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
BUILD = b"#!/bin/sh\nexit 0\n# new build"
NIGHTLY = BUILD + b" nightly"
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
        self.env.update(SHELL="/bin/bash", XDG_CONFIG_HOME=str(self.root / ".config"),
                        XDG_DATA_HOME=str(self.root / ".local/share"), ZDOTDIR=str(self.root))
        self.env.pop("ORBIST_MANIFEST_URL", None)
        self.env.pop("ORBIST_INSTALL_ARCH", None)
        self.env.pop("ORBIST_UPDATE_KEY", None)
        if WINDOWS:
            # Let powershell.exe build its default module path even when launched from pwsh.
            self.env.pop("PSMODULEPATH", None)

    def release(self, body=BUILD, version="v1.2.3", channel="stable", extra=(), name=NAME):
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

    def both_builds(self, body=BUILD):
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
        if not WINDOWS:
            lines = [f"orbist-manifest {data['schemaVersion']} {data['channel']} {data['version']}"]
            lines.extend(
                f"{a['os']} {a['arch']} {a.get('kind', 'desktop')} {a.get('sha256', '')} {a.get('url', '')}"
                for a in data["artifacts"]
            )
            self.sidecar = file.with_suffix(".txt")
            self.sidecar.write_bytes(("\n".join(lines) + "\n").encode("ascii"))
        return file.as_uri()

    def without_python(self):
        tools = self.root / "tools"
        tools.mkdir()
        for name in "uname sed tr sh curl awk tar gzip mktemp mkdir cat chmod mv rm wc grep".split():
            (tools / name).symlink_to(shutil.which(name))
        digest = "sha256sum" if shutil.which("sha256sum") else "shasum"
        (tools / digest).symlink_to(shutil.which(digest))
        self.env["PATH"] = str(tools)
        return tools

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

    def install(self, *args, timeout=60, **kwargs):
        return subprocess.run(
            **self.command(*args, **kwargs), stdin=subprocess.DEVNULL,
            capture_output=True, text=True, timeout=timeout,
        )

    def installed(self, result, body=BUILD, target=None):
        self.assertEqual(result.returncode, 0, result)
        target = target or self.target
        self.assertEqual(target.read_bytes(), body)
        self.assertEqual(list(target.parent.iterdir()), [target])


@unittest.skipUnless(os.environ.get("ORBIST_TEST_BINARY"), "run via headless enrollment test")
class PinnedEnrollment(Installer):
    def test_wrong_pin_refuses_trust(self):
        binary = Path(os.environ["ORBIST_TEST_BINARY"])
        home = os.environ["ORBIST_TEST_ADDRESS"]
        pin = os.environ["ORBIST_TEST_PIN"]
        wrong = ("B" if pin.startswith("A") else "A") + pin[1:]
        self.env["XDG_STATE_HOME"] = str(self.root)
        repo = self.root / "repo"
        (repo / ".orbist").mkdir(parents=True)
        (repo / ".orbist/config.toml").write_text('version=1\n[defaults.settings]\nmodel="private"\n')
        if platform.system() == "Linux" and shutil.which("strip"):
            stripped = self.root / "stripped"
            subprocess.run(["strip", "-o", stripped, binary], check=True)
            binary = stripped
        release = self.release()
        with zipfile.ZipFile(self.artifact, "w") as made:
            made.write(binary, NAME)
        digest = hashlib.sha256()
        with self.artifact.open("rb") as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(block)
        release["artifacts"][0]["sha256"] = digest.hexdigest()
        result = self.install("--yes", "--trusted-home", str(repo), "--enroll-home", home,
                              "--pin", wrong, manifest=self.manifest(release), timeout=180)
        self.assertNotEqual(result.returncode, 0, result)
        self.assertIn("home fingerprint mismatch", result.stderr)
        self.assertNotIn("compare_code", result.stdout)
        pending = self.root / "orbist/worker/enroll-request.json"
        self.assertFalse(pending.exists())
        self.assertFalse((self.root / "orbist/coordinator").exists())

        def enroll(fingerprint):
            return subprocess.run(
                [self.target, "--headless", "enroll", "--home", home, "--pin=" + fingerprint],
                capture_output=True, text=True, env=self.env, timeout=30,
            )

        accepted = enroll(pin)
        self.assertEqual(accepted.returncode, 0, accepted)
        self.assertEqual(json.loads(accepted.stdout)["response"]["status"], "pending")
        saved = pending.read_bytes()
        self.assertEqual(json.loads(saved)["home_fingerprint"], pin)
        self.assertNotEqual(enroll(wrong).returncode, 0)
        self.assertEqual(pending.read_bytes(), saved)


class CleanHost(Installer):
    @unittest.skipIf(WINDOWS, "Unix executable fixture")
    def test_trusted_home_and_enrollment(self):
        body = b'#!/bin/sh\n[ "$1" = --version ] && exit 0\nprintf "%s\\n" "$@" >> "$HOME/calls"\n'
        manifest = self.manifest(self.release(body))
        args = ("--yes", "--trusted-home", "a path", "--enroll-home", "127.0.0.1:1201")
        self.assertNotEqual(self.install(*args, manifest=manifest).returncode, 0)
        self.assertFalse(self.target.exists())
        self.installed(self.install(*args, "--pin", "fingerprint", manifest=manifest), body)
        self.assertEqual((self.root / "calls").read_text().splitlines(), [
            "--headless", "enroll", "--home", "127.0.0.1:1201", "--pin=fingerprint",
            "--headless", "config", "apply", "--repo", "a path", "--trust", "--inherit",
            "--install-tools",
        ])

    @unittest.skipIf(WINDOWS, "Unix executable fixture")
    def test_enrollment_refusal_fails_the_install(self):
        body = (
            b'#!/bin/sh\n[ "$1" = --version ] && exit 0\nprintf "%s\\n" "$@" >> "$HOME/calls"\n'
            b'case "$*" in *"--pin=wrong"*) echo "home identity pin mismatch" >&2; exit 1;; esac\n'
        )
        manifest = self.manifest(self.release(body))
        args = ("--yes", "--enroll-home", "127.0.0.1:1201", "--pin", "wrong")
        result = self.install(*args, manifest=manifest)
        self.assertNotEqual(result.returncode, 0, result)
        self.assertIn("pin mismatch", result.stderr)
        self.assertIn("Verification failed", result.stderr)
        for success in ("Enrolled", "enrolled", "Start the coordinator", "Start a worker"):
            self.assertNotIn(success, result.stdout)
        self.assertEqual((self.root / "calls").read_text().splitlines(), [
            "--headless", "enroll", "--home", "127.0.0.1:1201", "--pin=wrong",
        ])

    @unittest.skipIf(WINDOWS, "Unix executable fixture")
    def test_pending_approval_and_profile_reconciliation(self):
        body = (
            b'#!/bin/sh\n[ "$1" = --version ] && exit 0\nprintf "%s\\n" "$@" >> "$HOME/calls"\n'
            b'case "$*" in *" enroll "*) echo \'{"response":{"status":"pending"}}\';; esac\n'
        )
        manifest = self.manifest(self.release(body))
        result = self.install(
            "--yes", "--trusted-home", "a path", "--profile", "worker",
            "--enroll-home", "127.0.0.1:1201", "--pin", "fingerprint",
            manifest=manifest,
        )
        self.installed(result, body)
        self.assertIn("Installed ", result.stdout)
        self.assertIn("Pending approval:", result.stdout)
        self.assertNotIn("Verification failed", result.stderr)
        self.assertEqual((self.root / "calls").read_text().splitlines(), [
            "--headless", "enroll", "--home", "127.0.0.1:1201", "--pin=fingerprint",
            "--headless", "config", "apply", "--repo", "a path", "--trust", "--inherit",
            "--profile", "worker", "--install-tools",
        ])

    @unittest.skipIf(WINDOWS, "Unix executable fixture")
    def test_declining_dependencies_keeps_install_and_request_visible(self):
        body = (
            b'#!/bin/sh\n[ "$1" = --version ] && exit 0\nprintf "%s\\n" "$@" >> "$HOME/calls"\n'
            b'case "$*" in *"--install-tools"*) exit 0;; '
            b'*" config apply "*) echo "required coding tools are missing or out of date. Review diff and authorize --install-tools" >&2; exit 1;; esac\n'
        )
        manifest = self.manifest(self.release(body))
        result = self.install(
            "--yes", "--trusted-home", "a path", "--profile", "worker",
            "--no-install-tools", manifest=manifest,
        )
        self.installed(result, body)
        self.assertIn("Installed ", result.stdout)
        self.assertIn("Pending approval:", result.stdout)
        self.assertIn("--install-tools", result.stdout)
        self.assertEqual((self.root / "calls").read_text().splitlines(), [
            "--headless", "config", "apply", "--repo", "a path", "--trust", "--inherit",
            "--profile", "worker",
        ])

        import pty
        import termios

        (self.root / "calls").unlink()
        master, slave = pty.openpty()
        self.addCleanup(os.close, slave)
        self.addCleanup(os.close, master)
        attrs = termios.tcgetattr(slave)
        attrs[3] &= ~(termios.ECHO | termios.ECHONL)
        termios.tcsetattr(slave, termios.TCSANOW, attrs)
        os.write(master, b"y\nn\nn\n")
        interactive = subprocess.run(
            **self.command("--trusted-home", "a path", manifest=manifest),
            stdin=slave, capture_output=True, text=True, timeout=60,
        )
        self.installed(interactive, body)
        self.assertIn("Install approved dependencies", interactive.stdout)
        self.assertIn("Pending approval:", interactive.stdout)
        self.assertNotIn("--install-tools", (self.root / "calls").read_text())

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

    def test_channel_choice(self):
        stable = self.release()
        kept = self.artifact.with_name(f"stable-{self.artifact.name}")
        self.artifact.rename(kept)
        stable["artifacts"][0]["url"] = kept.as_uri()
        self.manifest(stable, "updates/stable/update-manifest.json")
        self.manifest(self.release(NIGHTLY, "v1.2.4-nightly.20261217.1", "nightly"),
                      "updates/nightly/update-manifest.json")
        base = ("--base-url", self.root.as_uri())
        cases = [("1", BUILD), ("", BUILD), ("2", NIGHTLY), ("nightly", NIGHTLY)]
        for answer, body in cases:
            with self.subTest(answer=answer):
                code, output = self.answer(*base, text=f"{answer}\ny\nn\n")
                self.assertEqual(code, 0, output)
                self.assertIn("2) nightly", output)
                self.assertEqual((self.prefix / "bin" / NAME).read_bytes(), body)
        code, output = self.answer(*base, text="3\n")
        self.assertNotEqual(code, 0, output)
        self.assertIn("Expected 1, 2, stable or nightly", output)
        code, output = self.answer(*base, "--channel", "nightly", text="y\nn\n")
        self.assertEqual(code, 0, output)
        self.assertNotIn("Choose a channel", output)

    def answer(self, *args, text):
        command = self.command(*args)
        if WINDOWS:
            result = subprocess.run(**command, input=text, capture_output=True, text=True, timeout=60)
            return result.returncode, result.stdout + result.stderr
        import pty
        import shlex

        options = shlex.join(str(part) for part in command["args"][2:])
        script = f"cat {shlex.quote(str(INSTALLER))} | sh -s -- {options}"
        child, terminal = pty.fork()
        if child == 0:
            os.execvpe("sh", ["sh", "-c", script], command["env"])
        os.write(terminal, text.encode())
        output = b""
        while True:
            try:
                block = os.read(terminal, 4096)
            except OSError:
                break
            if not block:
                break
            output += block
        os.close(terminal)
        return os.waitstatus_to_exitcode(os.waitpid(child, 0)[1]), output.decode()

    @unittest.skipUnless(platform.system() == "Linux", "Linux desktop")
    def test_desktop_menu_and_dependencies(self):
        share = self.root / "user data"
        self.env.update(XDG_DATA_HOME=str(share), DISPLAY=":1")
        entry = share / "applications/orbist.desktop"
        icon = share / "icons/hicolor/scalable/apps/orbist.svg"
        self.prefix = self.root / "space 90% done"
        self.target = self.prefix / "bin/orbist"
        self.target.parent.mkdir(parents=True)
        self.target.write_bytes(b"old")
        release = self.root / "os-release"
        self.env["ORBIST_OS_RELEASE"] = str(release)
        body = (b'#!/bin/sh\n[ "$1" = --version ] || exit 0\n'
                b'echo "error while loading shared libraries: libxkbcommon-x11.so.0" >&2\nexit 127\n')
        manifest = self.both_builds(body)
        for distro, hint in [("debian", "apt-get install"), ("fedora", "dnf install"),
                             ("arch", "pacman -S"), ("alpine", "apk add")]:
            release.write_text(f"ID={distro}\n")
            result = self.install("--yes", manifest=manifest)
            self.assertNotEqual(result.returncode, 0)
            for text in [hint, "libxkbcommon-x11.so.0", "--headless"]:
                self.assertIn(text, result.stderr)
            self.assertEqual(self.target.read_bytes(), b"old")
            self.assertFalse(share.exists())
        self.installed(self.install("--yes", "--headless", manifest=manifest), body + b"# headless")
        self.assertFalse(share.exists())
        manifest = self.manifest(self.release())
        dry = self.install("--dry-run", manifest=manifest)
        for text in [str(entry), str(icon), "--version", ".bashrc"]:
            self.assertIn(text, dry.stdout)
        self.assertFalse(share.exists())
        self.env.update(WSL_DISTRO_NAME="Ubuntu", DISPLAY="", WAYLAND_DISPLAY="")
        self.installed(self.install("--yes", manifest=manifest))
        self.assertFalse(share.exists())
        self.env["WAYLAND_DISPLAY"] = "wayland-0"
        self.installed(self.install("--yes", manifest=manifest))
        self.assertIn(f'Exec="{str(self.target).replace("%", "%%")}"', entry.read_text())
        self.assertIn("StartupWMClass=orbist", entry.read_text())
        self.assertEqual(icon.read_bytes(), (INSTALLER.parents[2] / "crates/desktop/assets/brand/app-icon.svg").read_bytes())
        self.prefix = self.root / "moved"
        self.target = self.prefix / "bin/orbist"
        self.installed(self.install("--yes", manifest=manifest))
        self.assertIn(f'Exec="{self.target}"', entry.read_text())
        if shutil.which("desktop-file-validate"):
            subprocess.run(["desktop-file-validate", entry], check=True, timeout=10)
        entry.write_text("custom launcher")
        self.installed(self.install("--yes", manifest=manifest))
        self.assertEqual(entry.read_text(), "custom launcher")

    @unittest.skipIf(WINDOWS, "shell installer")
    def test_path_setup(self):
        self.env["ORBIST_MANIFEST_URL"] = self.manifest(self.release())
        for shell, name in [("bash", ".bashrc"), ("zsh", ".zshrc"), ("fish", ".config/fish/conf.d/orbist.fish")]:
            self.env["SHELL"] = "/bin/" + shell
            profile = self.root / name
            line = (f"fish_add_path --path '{self.prefix}/bin'" if shell == "fish"
                    else f'''export PATH='{self.prefix}/bin':"$PATH"''')
            for args in [(), ("--yes",)]:
                result = self.install(*args)
                self.assertIn(line, result.stdout)
                self.assertFalse(profile.exists())
            for args, answers in [([], "y\nn\n"), (["--no-modify-path"], "y\n")]:
                code, output = self.answer(*args, text=answers)
                self.assertEqual(code, 0, output)
                self.assertFalse(profile.exists())
            self.installed(self.install("--yes", "--modify-path"))
            self.assertIn(line, profile.read_text())
            profile.unlink()
            code, output = self.answer("--modify-path", text="y\n")
            self.assertEqual(code, 0, output)
            self.assertNotIn("to PATH in", output)
            self.assertEqual(profile.read_text(), f"\n# >>> orbist PATH >>>\n{line}\n# <<< orbist PATH <<< (created)\n")
            profile.write_bytes(b"# mine")
            code, output = self.answer(text="y\ny\n")
            self.assertEqual(code, 0, output)
            self.assertEqual(output.count("to PATH in"), 1)
            original = profile.read_text()
            self.assertIn(line, original)
            self.assertTrue(original.startswith("# mine\n"))
            code, output = self.answer("--modify-path", text="y\n")
            self.assertEqual(code, 0, output)
            self.assertEqual(profile.read_text(), original)
            profile.unlink()
            target = self.root / shell
            target.write_text("# untouched")
            profile.symlink_to(target)
            code, output = self.answer("--modify-path", text="y\n")
            self.assertEqual(code, 0, output)
            self.assertTrue(profile.is_symlink())
            self.assertEqual(target.read_text(), "# untouched")
        self.env["PATH"] += ":" + str(self.prefix / "bin")
        self.assertNotIn("PATH", self.install("--yes").stdout)

    @unittest.skipIf(WINDOWS, "shell installer")
    def test_path_block_is_per_prefix(self):
        self.env["ORBIST_MANIFEST_URL"] = self.manifest(self.release())
        profile = self.root / ".bashrc"
        first = self.prefix
        second = self.root / "second prefix"
        for prefix in (first, second, second, first):
            self.prefix = prefix
            self.target = prefix / "bin/orbist"
            self.installed(self.install("--yes", "--modify-path"))
        text = profile.read_text()
        for prefix in (first, second):
            self.assertEqual(text.count(f"""export PATH='{prefix}/bin':"$PATH"\n"""), 1)
        self.assertEqual(text.count("# >>> orbist PATH >>>"), 2)
        result = self.install("--yes", "--modify-path")
        self.assertIn("already in", result.stdout)

    @unittest.skipUnless(platform.system() == "Linux", "Linux desktop")
    def test_glibc_failure_is_not_a_library_hint(self):
        self.env.update(DISPLAY=":1")
        self.target.parent.mkdir(parents=True)
        self.target.write_bytes(b"old")
        body = (b'#!/bin/sh\n[ "$1" = --version ] || exit 0\n'
                b'echo "orbist: /lib/x86_64-linux-gnu/libc.so.6: version GLIBC_2.39 not found (required by orbist)" >&2\nexit 1\n')
        result = self.install("--yes", manifest=self.both_builds(body))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("newer glibc", result.stderr)
        for text in ["libxkbcommon", "apt-get", "dnf", "--headless"]:
            self.assertNotIn(text, result.stderr)
        self.assertEqual(self.target.read_bytes(), b"old")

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
                self.installed(result, BUILD + b"# headless" if mode else BUILD, self.root / ".local/bin/orbist")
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
            self.without_python()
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
        if not WINDOWS:
            self.sidecar.unlink()
            self.target.parent.mkdir(parents=True)
            self.target.write_bytes(b"old build")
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
                    self.assertEqual(self.target.read_bytes(), b"old build")
                    self.assertEqual(list(self.target.parent.iterdir()), [self.target])
                else:
                    self.assertFalse(self.prefix.exists())

    @unittest.skipIf(WINDOWS, "shell installer")
    def test_python_free_install(self):
        manifest = self.both_builds()
        self.sidecar.unlink()
        self.installed(self.install("--yes", manifest=manifest))
        self.without_python()
        manifest = self.both_builds()
        (self.root / "trusted.json").unlink()
        self.installed(self.install("--yes", "--headless", manifest=manifest), BUILD + b"# headless")
        self.installed(self.install("--yes", manifest=manifest))
        data = self.release(version="v1.2.3-alpha.1", channel="alpha")
        item = data["artifacts"][0]
        item["sha256"] = item["sha256"].upper()
        data["artifacts"].append(dict(item, os="windows", url="https://example.org/windows.zip"))
        self.manifest(data, "download/v1.2.3-alpha.1/update-manifest.json")
        self.installed(self.install("--yes", "--base-url", self.root.as_uri(),
                                    "--version", data["version"], "--channel", "alpha"))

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

        manifest = self.manifest(self.release(BUILD + b"x" * 1024 * 1024))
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
        self.assertEqual(self.target.read_bytes(), BUILD + b"x" * 1024 * 1024)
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
        mirror = os.environ.get("ORBIST_INSTALLER_MIRROR")
        nightly = "v1.3.0-nightly.20261217.1"
        for version, channel in [("", "stable"), ("", "nightly"), ("v1.2.3", "stable"),
                                 (nightly, "nightly"), ("v1.3.0-alpha.1", "alpha")]:
            route = f"download/{version}" if version else f"updates/{channel}"
            path = f"{route}/update-manifest.json"
            options = ["--channel", channel]
            base = "https://orbister.github.io/orbist"
            if version:
                options += ["--version", version]
                base = "https://github.com/orbister/orbist/releases"
            dry = self.install("--dry-run", *options)
            self.assertEqual(dry.returncode, 0, dry)
            self.assertIn(f"Manifest: {base}/{path}", dry.stdout)
            latest = nightly if channel == "nightly" else "v2.0.0"
            data = self.release(BUILD + route.encode(), version or latest, channel)
            data["artifacts"].insert(0, {"os": "other", "arch": "other"})
            url = self.manifest(data, "releases/" + path)
            result = self.install("--yes", "--base-url", root, *options)
            self.installed(result, BUILD + route.encode())
            self.assertIn("Manifest: " + url, result.stdout)
            if mirror:
                self.assertTrue(mirror.startswith("https://"))
                self.target.unlink()
                live = self.install("--yes", "--base-url", mirror, *options)
                self.assertEqual(live.returncode, 0, live)
                self.assertIn(f"Manifest: {mirror.rstrip('/')}/{path}", live.stdout)
                self.assertGreater(self.target.stat().st_size, 0)

    def test_channel_eligibility(self):
        for sidecar in ([False] if WINDOWS else [False, True]):
            if sidecar:
                self.without_python()
            for channel, version in [("stable", "v1.3.0"), ("nightly", "v1.3.0-nightly.20261217.2"),
                                     ("alpha", "v1.3.0-alpha.1")]:
                manifest = self.manifest(self.release(version=version, channel=channel))
                self.installed(self.install("--yes", "--channel", "nightly", manifest=manifest))
                if channel != "stable":
                    self.assertNotEqual(self.install("--yes", manifest=manifest).returncode, 0)
                    self.assertNotEqual(self.install("--dry-run", "--version", version).returncode, 0)
            for channel, version in [("nightly", "v1.2.3-nightly.123.1"), ("other", "v1.2.3"),
                                     ("stable", "v1.2.3-nightly.20261217.1")]:
                manifest = self.manifest(self.release(version=version, channel=channel))
                result = self.install("--yes", "--channel", "nightly", manifest=manifest)
                self.assertNotEqual(result.returncode, 0, result)
                self.assertIn("schema, channel or version", result.stderr)

    def test_exact_override_and_refusals(self):
        data = self.release()
        result = self.install("--yes", "--base-url", self.root.as_uri(), manifest=self.manifest(data))
        self.installed(result)
        self.target.unlink()
        for artifacts, args, reason in [
            ([], [], "exactly one matching artifact"),
            ([dict(data["artifacts"][0], arch="other")], [], "exactly one matching artifact"),
            (data["artifacts"], ["--version", "v1.2.4"], "schema, channel or version"),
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

    def test_missing_signature(self):
        self.env["ORBIST_UPDATE_KEY"] = "test"
        self.assert_kept(self.install("--yes", manifest=self.manifest(self.release())))

    @unittest.skipUnless(shutil.which("minisign"), "requires minisign")
    def test_signatures(self):
        def minisign(*args):
            subprocess.run(["minisign", *args], cwd=self.root, check=True, capture_output=True, timeout=10)

        minisign("-G", "-W", "-s", "secret", "-p", "public")
        self.env["ORBIST_UPDATE_KEY"] = (self.root / "public").read_text().splitlines()[1]
        manifest = self.manifest(self.release())
        minisign("-S", "-s", "secret", "-m", self.artifact)
        manifests = [self.root / "trusted.json"]
        if not WINDOWS:
            manifests.append(self.sidecar)
        for path in manifests:
            minisign("-S", "-s", "secret", "-m", path)
            if path.suffix == ".txt":
                tools = self.without_python()
                (tools / "minisign").symlink_to(shutil.which("minisign"))
            for signed in [self.artifact, path]:
                signature = Path(str(signed) + ".minisig")
                valid = signature.read_bytes()
                signature.write_bytes(b"bad signature")
                self.assert_kept(self.install("--yes", manifest=manifest))
                signature.write_bytes(valid)
            self.installed(self.install("--yes", manifest=manifest))
            self.target.write_bytes(b"old build")

    @unittest.skipIf(WINDOWS, "shell installer")
    def test_sidecar_refusals(self):
        tools = self.without_python()
        manifest = self.manifest(self.release())
        header, entry = self.sidecar.read_text().splitlines()
        for line in ["", entry, entry + " extra", entry + "\r", entry + "\x00", entry + "\t",
                     entry.replace(" ", "  ", 1), entry.replace(" ", "\t", 1)]:
            with self.subTest(line=line):
                self.sidecar.write_text(f"{header}\n{entry}\n{line}\n")
                self.assert_kept(self.install("--yes", manifest=manifest))
        for index, value in [(0, "other"), (1, "x86"), (2, "cli"), (3, "aaa"),
                             (3, "g" * 64), (4, "http://example.org")]:
            with self.subTest(index=index, value=value):
                fields = entry.split()
                fields[2] = "headless"
                fields[index] = value
                self.sidecar.write_text(f"{header}\n{entry}\n{' '.join(fields)}\n")
                self.assert_kept(self.install("--yes", manifest=manifest))
        for bad in ["other 1 stable v1.2.3", header.replace(" 1 ", " 01 "), header + " extra",
                    header.replace("stable", "alpha"), header + "-alpha.1", header + "x"]:
            self.sidecar.write_text(f"{bad}\n{entry}\n")
            self.assert_kept(self.install("--yes", manifest=manifest))
        self.sidecar.write_text(f"{header}\n{entry}\n")
        for flags in [("--version", "v1.2.4"), ("--headless",)]:
            self.assert_kept(self.install("--yes", *flags, manifest=manifest))
        result = self.install("--yes", manifest=manifest.removesuffix(".json"))
        self.assert_kept(result)
        self.assertIn("Install Python 3", result.stderr)
        curl = tools / "curl"
        curl.unlink()
        curl.write_text('#!/bin/sh\nwhile [ "$1" != -o ]; do shift; done\ncat trusted.txt > "$2"\n')
        curl.chmod(0o755)
        result = self.install("--yes", manifest="https://example.org/trusted.json")
        self.assert_kept(result)
        self.assertIn("Invalid SHA256 or URL", result.stderr)
        for tool in ("awk", "tar", "sha256sum" if shutil.which("sha256sum") else "shasum"):
            path = tools / tool
            path.unlink()
            result = self.install("--yes", manifest=manifest)
            self.assert_kept(result)
            self.assertIn("Install ", result.stderr)
            self.assertIn(tool, result.stderr)
            path.symlink_to(shutil.which(tool))

    @unittest.skipIf(WINDOWS, "shell installer")
    def test_python_free_archive_refusals(self):
        tools = self.without_python()
        for name, extra in [("../orbist", []), ("/orbist", []), (NAME, [("extra", b"x")])]:
            manifest = self.manifest(self.release(name=name, extra=extra))
            self.assert_kept(self.install("--yes", manifest=manifest))
        for kind in [tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.DIRTYPE, tarfile.REGTYPE]:
            data = self.release()
            with tarfile.open(self.artifact, "w:gz") as made:
                info = tarfile.TarInfo(NAME)
                info.type = kind
                if kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
                    info.linkname = str(self.target)
                made.addfile(info)
            data["artifacts"][0]["sha256"] = hashlib.sha256(self.artifact.read_bytes()).hexdigest()
            self.assert_kept(self.install("--yes", manifest=self.manifest(data)))
        tar = tools / "tar"
        tar.unlink()
        tar.write_text("#!/bin/sh\n: > tar-called\nexit 1\n")
        tar.chmod(0o755)
        data = self.release()
        data["artifacts"][0]["sha256"] = "0" * 64
        result = self.install("--yes", manifest=self.manifest(data))
        self.assert_kept(result)
        self.assertIn("SHA256 mismatch", result.stderr)
        self.assertFalse((self.root / "tar-called").exists())

    def test_checksum_precedes_extraction(self):
        for size in [None, 20]:
            manifest = self.manifest(self.release())
            content = self.artifact.read_bytes()
            self.artifact.write_bytes(content[:size] if size else content + b"tampered")
            result = self.install("--yes", manifest=manifest)
            self.assert_kept(result)
            self.assertIn("Verification failed", result.stderr)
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
        bodies = [BUILD + bytes([i]) * 1_000_000 for i in range(1, 4)]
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
