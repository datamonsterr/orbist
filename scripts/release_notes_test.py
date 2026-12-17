"""Exercise the CLI against a private ledger without touching the checkout."""

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class ReleaseNotesTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        for name in ("scripts/release-notes.py", "packaging/release-identity.json"):
            (self.root / name).parent.mkdir()
            shutil.copy(ROOT / name, self.root / name)
        self.change = self.root / "release-notes/changes/a.json"
        self.pin = self.root / "release-notes/releases/v1.0.0.json"
        self.change.parent.mkdir(parents=True)
        self.pin.parent.mkdir()
        self.entry = dict(id="one", area="crew", kind="fix", title="Resume crew",
                          body="Keep progress.", docsPages=["docs/crew"], highlight=2)
        self.other = dict(self.entry, id="two", area="devices", kind="feature",
                          title="Pair phones", highlight=1)
        self.data = dict(entries=[self.entry, self.other],
                         exclusions=[dict(id="skip", reason="Internal")])
        self.save()

    def save(self):
        self.change.write_text(json.dumps(self.data))

    def cli(self, *args, fails=False):
        proc = subprocess.run([sys.executable, "scripts/release-notes.py", *args],
                              cwd=self.root, capture_output=True, text=True)
        if fails:
            self.assertNotEqual(proc.returncode, 0, args)
            self.assertNotIn("Traceback", proc.stderr)
            return proc.stderr
        self.assertEqual(proc.returncode, 0, proc.stderr)
        return proc.stdout

    def test_validate_schema(self):
        self.cli("validate")
        for key, bad in [("extra", True), ("kind", "news"), ("area", "unknown"),
                         ("id", "skip"), ("title", " "), ("body", 1),
                         ("highlight", True), ("docsPages", [""]), ("docsPages", "docs")]:
            with self.subTest(key=key):
                self.data["entries"][0] = dict(self.entry, **{key: bad})
                self.save()
                self.cli("validate", fails=True)
        self.change.write_text("{")
        self.cli("validate", fails=True)
        self.change.write_text('{"entries":[],"entries":[],"exclusions":[]}')
        self.assertIn("duplicate key", self.cli("validate", fails=True))

    def test_cross_file_duplicate_and_exclusions(self):
        path = self.change.with_name("b.json")
        for bad in [dict(id="two", reason="internal"), dict(id="abc", reason=" "),
                    dict(id="abc", reason="internal", body="oops")]:
            path.write_text(json.dumps(dict(entries=[], exclusions=[bad])))
            self.cli("validate", fails=True)

    def test_release_validation(self):
        for bad in [dict(entries=["skip"]), dict(entries=["one", "one"]),
                    dict(entries=[], extra=1), dict(entries=[], version="v1.0.1")]:
            self.pin.write_text(json.dumps(dict({"version": "v1.0.0"}, **bad)))
            self.cli("validate", fails=True)

    def test_pin_and_history(self):
        self.pin.write_text(json.dumps(dict(version="v1.0.0", entries=["one"])))
        self.cli("validate")
        pinned = self.cli("changelog", "--version", "v1.0.0")
        self.assertIn("### Crew\n\n#### Fixes", pinned)
        self.assertNotIn("Pair phones", pinned)
        self.assertNotIn("Resume crew", self.cli("store-notes"))
        self.assertIn("Resume crew", self.cli("store-notes", "--version", "v1.0.0"))
        self.cli("changelog", "--out", "log.md")
        full = (self.root / "log.md").read_text()
        self.assertLess(full.index("Pair phones"), full.index("## v1.0.0"))
        self.assertEqual(full.count("Resume crew"), 1)
        self.assertNotIn("Internal", full)
        self.cli("changelog", "--version", "nightly", fails=True)

    def test_pinned_audiences(self):
        self.pin.write_text(json.dumps(dict(version="v1.0.0", entries=["one", "two"])))
        self.data["entries"].append(dict(self.entry, id="later", title="New draft"))
        self.save()
        version = ["--version", "v1.0.0"]
        manifest = json.loads(self.cli("manifest", *version, "--channel", "stable"))
        self.assertEqual(manifest["changes"], [self.entry, self.other])
        self.assertEqual(manifest["highlights"], ["two", "one"])
        notes = self.cli("changelog", *version)
        store = self.cli("store-notes", *version, "--max-chars", "500")
        self.assertEqual(store, "\n".join(f"- {e['title']}: {e['body']}" for e in manifest["changes"]))
        for output in (notes, store):
            self.assertNotIn("New draft", output)
            self.assertNotIn("Internal", output)
            for entry in manifest["changes"]:
                self.assertEqual(output.count(entry["title"]), 1)
        for command in ("changelog", "whats-new-md"):
            draft, released = self.cli(command).split("## v1.0.0")
            self.assertIn("New draft", draft)
            self.assertNotIn("New draft", released)
            self.assertNotIn("Internal", released)
            for entry in manifest["changes"]:
                self.assertNotIn(entry["title"], draft)
                self.assertEqual(released.count(entry["title"]), 1)

    def test_starlight(self):
        self.cli("whats-new-md", "--out", "docs/whats-new.md")
        md = (self.root / "docs/whats-new.md").read_text()
        self.assertTrue(md.startswith('---\ntitle: "What\'s new"\ndescription:'))
        self.assertIn("\n---\n\n## Unreleased", md)
        self.assertIn("#### Features", md)

    def test_store_limits(self):
        self.entry["body"] = "é" * (500 - len(self.cli("store-notes")) + len(self.entry["body"]))
        self.save()
        exact = self.cli("store-notes")
        self.assertEqual(len(exact), 500)
        self.assertFalse(exact.endswith("…"))
        self.entry["body"] = "é" * 600
        self.save()
        self.assertEqual(len(self.cli("store-notes")), 500)
        for limit in (1, 40):
            notes = self.cli("store-notes", "--max-chars", str(limit))
            self.assertLessEqual(len(notes), limit)
            self.assertTrue(notes.endswith("…"))
            self.assertNotIn("**", notes)
        self.cli("store-notes", "--max-chars", "0", fails=True)

    def test_manifest(self):
        cmd = ["manifest", "--version", "v1.0.0", "--channel", "stable"]
        sidecar = self.root / "update-manifest.txt"
        cmd.extend(["--sidecar-out", sidecar])
        data = json.loads(self.cli(*cmd))
        self.assertEqual(sidecar.read_bytes(), b"orbist-manifest 1 stable v1.0.0\n")
        self.assertEqual(data["schemaVersion"], 1)
        self.assertEqual(data["version"], "v1.0.0")
        self.assertEqual(data["channel"], "stable")
        self.assertEqual(data["minSupportedVersion"], "v0.0.0")
        self.assertIsNotNone(datetime.fromisoformat(data["publishedAt"]).tzinfo)
        self.assertEqual(data["highlights"], ["two", "one"])
        self.assertEqual(data["changes"], self.data["entries"])
        self.assertEqual(data["artifacts"], [])
        artifact = dict(os="linux", arch="arm64", url="https://example.org/pkg", sha256="a"*64)
        path = self.root / "assets.json"
        cmd.extend(["--artifacts-json", path, "--base-url", "https://example.org/"])
        artifacts = [artifact, dict(artifact, kind="headless", url="https://example.org/headless"),
                     dict(artifact, os="windows", sha256="b"*64, url="https://example.org/pkg.zip")]
        path.write_text(json.dumps(artifacts))
        self.cli(*cmd, "--out", "manifest.json")
        data = json.loads((self.root / "manifest.json").read_text())
        self.assertEqual(data["releaseNotesUrl"], "https://example.org/docs/whats-new/")
        self.assertEqual(data["artifacts"], artifacts)
        header, *rows, end = sidecar.read_bytes().decode("ascii").split("\n")
        self.assertEqual(end, "")
        self.assertEqual(header.split(" "), ["orbist-manifest", "1", data["channel"], data["version"]])
        self.assertEqual([row.split(" ") for row in rows], [
            [a["os"], a["arch"], a.get("kind", "desktop"), a["sha256"], a["url"]]
            for a in data["artifacts"]
        ])
        sidecar.unlink()
        for char in (" ", "\t", "\n", "\x00", "\x7f", "é"):
            path.write_text(json.dumps([dict(artifact, url=artifact["url"] + char + "pkg")]))
            self.assertIn("sidecar fields", self.cli(*cmd, fails=True))
            self.assertFalse(sidecar.exists())
        for invalid in [[artifact, artifact], [artifact, dict(artifact, kind="desktop")],
                        [dict(artifact, kind="unknown")], [dict(artifact, sha256="bad")],
                        [dict(artifact, url="file:///tmp/pkg")], {}]:
            path.write_text(json.dumps(invalid))
            self.cli(*cmd, fails=True)
        self.cli("manifest", "--version", "v1.0.0", "--channel", "beta", fails=True)
        self.cli("manifest", "--version", "v1.0.0", "--channel", "alpha", fails=True)
        alpha = ["manifest", "--version", "v1.0.0-alpha.1", "--channel"]
        self.cli(*alpha, "stable", fails=True)
        self.assertEqual(json.loads(self.cli(*alpha, "alpha"))["channel"], "nightly")

    def test_nightly_and_promotion(self):
        def git(*args):
            subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)

        git("init")
        git("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "--allow-empty", "-m", "init")
        first = self.cli("next-nightly").strip()
        self.assertRegex(first, r"^v0\.1\.0-nightly\.[0-9]{8}\.1$")
        git("tag", first)
        git("tag", "v1.2.9")
        git("tag", "v1.2.10")
        git("tag", "v9.0.0-alpha.1")
        next_tag = self.cli("next-nightly").strip()
        self.assertEqual(next_tag, first.replace("v0.1.0", "v1.2.11")[:-1] + "2")
        git("tag", next_tag)
        for bump, expected in [("auto", "v1.2.11"), ("patch", "v1.2.11"), ("minor", "v1.3.0"), ("major", "v2.0.0")]:
            self.assertEqual(self.cli("promote", "--bump", bump).split(), [next_tag, expected])
        for invalid in ("v1.2.10", "v9.0.0-alpha.1", next_tag + "0"):
            self.cli("promote", "--nightly-tag", invalid, fails=True)
        git("tag", "v1.2.11")
        self.cli("promote", fails=True)

    def test_stable_includes_nightly_changes(self):
        nightly = "v1.0.1-nightly.20261217.1"
        self.pin.write_text(json.dumps(dict(version="v1.0.0", entries=["one"])))
        pin = self.cli("pin", "--version", nightly)
        self.assertEqual(json.loads(pin)["entries"], ["two"])
        self.pin.with_name(nightly + ".json").write_text(pin)
        data = json.loads(self.cli("manifest", "--version", nightly, "--channel", "nightly"))
        self.assertEqual(data["changes"], [self.other])
        self.assertEqual(json.loads(self.cli("pin", "--version", nightly[:-1] + "2"))["entries"], [])
        self.assertEqual(json.loads(self.cli("pin", "--version", "v1.0.1"))["entries"], ["two"])
        self.assertEqual(json.loads(self.cli("pin", "--version", "v1.0.0"))["entries"], ["one"])


if __name__ == "__main__":
    unittest.main()
