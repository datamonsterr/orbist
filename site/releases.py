"""Collect published Orbist pins and stage the newest complete Pages feeds."""

import argparse
import json
import os
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
API = "repos/" + os.environ.get("GITHUB_REPOSITORY", "orbister/orbist") + "/releases"
TAG = re.compile(r"v(\d+)\.(\d+)\.(\d+)(?:-(?:nightly\.(\d{8})|alpha)\.(\d+))?", re.ASCII)
MANIFESTS = ("update-manifest.json", "update-manifest.txt")


def download(asset_id):
    return subprocess.check_output([
        "gh", "api", f"{API}/assets/{int(asset_id)}", "-H", "Accept: application/octet-stream"
    ])


def stage(releases, pins_only, stable_only=False):
    pins = ROOT / "release-notes/releases"
    pins.mkdir(parents=True, exist_ok=True)
    feeds = {}
    for release in releases:
        tag = release["tag_name"]
        match = TAG.fullmatch(tag)
        if release["draft"] or not match or (stable_only and "-" in tag):
            continue
        assets = {asset["name"]: asset["id"] for asset in release["assets"]
                  if asset["state"] == "uploaded"}
        pin = pins / f"{tag}.json"
        if "release-entries.json" in assets and not pin.exists():
            pin.write_bytes(download(assets["release-entries.json"]))

        if pins_only or not all(name in assets for name in MANIFESTS):
            continue
        major, minor, patch, date, attempt = match.groups()
        stable = attempt is None
        if stable and release["prerelease"]:
            continue
        version = (int(major), int(minor), int(patch), stable, int(date or 0), int(attempt or 0))
        for channel in ("stable", "nightly") if stable else ("nightly",):
            if channel not in feeds or version > feeds[channel][0]:
                feeds[channel] = (version, assets)

    for channel, (_, assets) in feeds.items():
        target = ROOT / "site/public/updates" / channel
        target.mkdir(parents=True, exist_ok=True)
        for manifest in MANIFESTS:
            for name in (manifest, manifest + ".minisig"):
                if name in assets:
                    (target / name).write_bytes(download(assets[name]))
                else:
                    (target / name).unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pins-only", action="store_true")
    parser.add_argument("--stable-only", action="store_true")
    args = parser.parse_args()
    pages = json.loads(subprocess.check_output([
        "gh", "api", "--paginate", "--slurp", f"{API}?per_page=100"
    ]))
    stage((release for page in pages for release in page), args.pins_only, args.stable_only)


if __name__ == "__main__":
    main()
