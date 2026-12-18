import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import releases


def release(tag, names=releases.MANIFESTS, start=1, **flags):
    return {
        "tag_name": tag, "draft": False, "prerelease": "-" in tag, **flags,
        "assets": [{"name": name, "id": i, "state": "uploaded"}
                   for i, name in enumerate(names, start=start)],
    }


class ReleasesTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.feeds = self.root / "site/public/updates"
        self.pins = self.root / "release-notes/releases"
        root = patch.object(releases, "ROOT", self.root)
        root.start()
        self.addCleanup(root.stop)

    def test_pins_only_across_pages(self):
        self.pins.mkdir(parents=True)
        committed = self.pins / "v1.0.0.json"
        committed.write_bytes(b"committed")
        pin = ["release-entries.json"]
        pages = [[release("v1.0.0", pin), release("v1.0.1", pin, draft=True)],
                 [release("v1.1.0-nightly.20261212.1", pin), release("v0.1.0")]]
        with patch("sys.argv", ["releases.py", "--pins-only"]), patch(
            "subprocess.check_output", side_effect=[json.dumps(pages), b"pin"]
        ) as gh:
            releases.main()
        self.assertIn("--paginate", gh.call_args_list[0].args[0])
        self.assertEqual(committed.read_bytes(), b"committed")
        self.assertEqual((self.pins / "v1.1.0-nightly.20261212.1.json").read_bytes(), b"pin")
        self.assertFalse((self.pins / "v1.0.1.json").exists())
        self.assertFalse(self.feeds.exists())

    @patch("releases.download", side_effect=lambda asset: bytes([asset]))
    def test_older_promotion_ignores_newer_nightly_entries(self, download):
        names = ["release-entries.json"]
        releases.stage([release("v1.0.0", names),
                        release("v1.0.1-nightly.20261217.1", names)], True, stable_only=True)
        self.assertEqual(list(self.pins.iterdir()), [self.pins / "v1.0.0.json"])
        download.assert_called_once()

    @patch("releases.download", side_effect=lambda asset: bytes([asset]))
    def test_numeric_order_and_optional_signatures(self, download):
        signed = [name + suffix for name in releases.MANIFESTS for suffix in ("", ".minisig")]
        releases.stage([
            release("v1.10.0", signed), release("v1.9.0"),
            release("v1.11.0-nightly.20261217.10"),
            release("v1.11.0-nightly.20261217.9", signed),
            release("v2.0.0", signed, draft=True), release("v3.0.0", signed, prerelease=True),
            release("v4.0.0", ["update-manifest.json"]),
        ], False)
        for i, name in enumerate(signed, 1):
            self.assertEqual((self.feeds / "stable" / name).read_bytes(), bytes([i]))
        for i, name in enumerate(releases.MANIFESTS, 1):
            self.assertEqual((self.feeds / "nightly" / name).read_bytes(), bytes([i]))
        self.assertEqual(download.call_count, 6)

    @patch("releases.download", side_effect=lambda asset: bytes([asset]))
    def test_promotion(self, download):
        releases.stage([
            release("v1.0.0"),
            release("v1.0.0-nightly.20261217.1", start=3),
        ], False)
        for channel in ("stable", "nightly"):
            self.assertEqual((self.feeds / channel / "update-manifest.txt").read_bytes(), bytes([2]))

    @patch("releases.download", side_effect=lambda asset: bytes([asset]))
    def test_v0_1_1_publishes_stable_and_nightly_manifests(self, download):
        signed = [name + suffix for name in releases.MANIFESTS for suffix in ("", ".minisig")]
        releases.stage([
            release("v0.1.0-nightly.20261217.3", signed, start=10),
            release("v0.1.1", signed, start=20),
        ], False)
        for channel in ("stable", "nightly"):
            for i, name in enumerate(signed, 20):
                self.assertEqual((self.feeds / channel / name).read_bytes(), bytes([i]))


if __name__ == "__main__":
    unittest.main()
