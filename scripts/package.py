#!/usr/bin/env python3
"""Sign, archive and digest the Orbist executable for one release."""

import argparse
import gzip
import hashlib
import io
import itertools
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tarfile
import zipfile

SYSTEMS = ("linux", "macos", "windows")
ARCHES = ("x86_64", "arm64")
PREVIEW = "v0.0.0"
IDENTITY = Path(__file__).resolve().parents[1] / "packaging/release-identity.json"
NEEDS = {
    "linux": [],
    "macos": ["MACOS_SIGN_IDENTITY", "APPLE_API_KEY_PATH", "APPLE_API_KEY_ID", "APPLE_API_ISSUER_ID"],
    "windows": ["WINDOWS_CERTIFICATE_PATH", "WINDOWS_CERTIFICATE_PASSWORD"],
}


def archive_name(version, system, arch, kind):
    suffix = "-headless" if kind == "headless" else ""
    return f"orbist-{version}-{system}-{arch}{suffix}.{'zip' if system == 'windows' else 'tar.gz'}"


def sign(args):
    if args.test_signer:
        if args.version != PREVIEW:
            sys.exit(f"--test-signer only signs the {PREVIEW} preview")
        subprocess.run([args.test_signer, args.binary], check=True)
        return
    missing = [name for name in NEEDS[args.os] if not os.environ.get(name)]
    if missing:
        sys.exit("Cannot sign. Set " + ", ".join(missing))
    env = os.environ
    if args.os == "macos":
        subprocess.run(["codesign", "--force", "--options", "runtime", "--timestamp",
                        "--identifier", json.loads(IDENTITY.read_text())["desktop"],
                        "--sign", env["MACOS_SIGN_IDENTITY"], args.binary], check=True)
        upload = args.binary.with_suffix(".notarize.zip")
        subprocess.run(["ditto", "-c", "-k", args.binary, upload], check=True)
        subprocess.run(["xcrun", "notarytool", "submit", upload, "--wait",
                        "--key", env["APPLE_API_KEY_PATH"], "--key-id", env["APPLE_API_KEY_ID"],
                        "--issuer", env["APPLE_API_ISSUER_ID"]], check=True)
        subprocess.run(["codesign", "--verify", "--strict", args.binary], check=True)
        upload.unlink()
    elif args.os == "windows":
        subprocess.run(["signtool", "sign", "/fd", "SHA256", "/tr", "http://timestamp.digicert.com",
                        "/td", "SHA256", "/f", env["WINDOWS_CERTIFICATE_PATH"],
                        "/p", env["WINDOWS_CERTIFICATE_PASSWORD"], args.binary], check=True)
        subprocess.run(["signtool", "verify", "/pa", args.binary], check=True)


def archive(args):
    body = args.binary.read_bytes()
    args.out.mkdir(parents=True, exist_ok=True)
    made = args.out / archive_name(args.version, args.os, args.arch, args.kind)
    if args.os == "windows":
        with zipfile.ZipFile(made, "w", zipfile.ZIP_DEFLATED) as output:
            entry = zipfile.ZipInfo("orbist.exe", (1980, 1, 1, 0, 0, 0))
            entry.compress_type = zipfile.ZIP_DEFLATED
            entry.external_attr = 0o100755 << 16
            output.writestr(entry, body)
    else:
        with made.open("wb") as raw, gzip.GzipFile(fileobj=raw, mode="wb", filename="", mtime=0) as packed:
            with tarfile.open(fileobj=packed, mode="w", format=tarfile.USTAR_FORMAT) as output:
                entry = tarfile.TarInfo("orbist")
                entry.size, entry.mode = len(body), 0o755
                output.addfile(entry, io.BytesIO(body))
    print(made)


def artifacts(args):
    listed, missing = [], []
    for system in SYSTEMS:
        kinds = ("desktop",) if system == "windows" else ("desktop", "headless")
        for arch, kind in itertools.product(ARCHES, kinds):
            name = archive_name(args.version, system, arch, kind)
            path = args.dir / name
            if not path.is_file():
                missing.append(name)
                continue
            listed.append({"kind": kind, "os": system, "arch": arch, "url": f"{args.base_url.rstrip('/')}/{name}",
                           "sha256": hashlib.sha256(path.read_bytes()).hexdigest()})
    if missing:
        sys.exit("Missing archives: " + ", ".join(missing))
    args.out.write_text(json.dumps(listed, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True)
    for run in (sign, archive, artifacts):
        sub = commands.add_parser(run.__name__)
        sub.set_defaults(run=run)
        sub.add_argument("--version", required=True)
        if run is artifacts:
            sub.add_argument("--dir", type=Path, required=True)
            sub.add_argument("--base-url", required=True)
            sub.add_argument("--out", type=Path, required=True)
            continue
        sub.add_argument("--os", choices=SYSTEMS, required=True)
        sub.add_argument("--binary", type=Path, required=True)
        if run is sign:
            sub.add_argument("--test-signer", type=Path)
        else:
            sub.add_argument("--kind", choices=("desktop", "headless"), default="desktop")
            sub.add_argument("--arch", choices=ARCHES, required=True)
            sub.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|nightly\.[0-9]{8})\.[0-9]+)?", args.version):
        parser.error("expected version vX.Y.Z or vX.Y.Z-nightly.YYYYMMDD.N")
    args.run(args)


if __name__ == "__main__":
    main()
