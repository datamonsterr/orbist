#!/usr/bin/env python3
"""Sign, archive and digest the Orbist executable for one release."""

import argparse
import gzip
import hashlib
import io
import itertools
import json
import os
import plistlib
import re
import shutil
import tempfile
import time
from pathlib import Path
import subprocess
import sys
import tarfile
import zipfile

SYSTEMS = ("linux", "macos", "windows")
ARCHES = ("x86_64", "arm64")
PREVIEW = "v0.0.0"
ROOT = Path(__file__).resolve().parents[1]
PACKAGING = ROOT / "packaging"
IDENTITY = PACKAGING / "release-identity.json"
LAYOUT = json.loads((PACKAGING / "install-layout.json").read_text())
NEEDS = {
    "linux": [],
    "macos": ["MACOS_SIGN_IDENTITY", "APPLE_API_KEY_PATH", "APPLE_API_KEY_ID", "APPLE_API_ISSUER_ID"],
    "windows": ["WINDOWS_CERTIFICATE_PATH", "WINDOWS_CERTIFICATE_PASSWORD"],
}


def archive_name(version, system, arch, kind):
    suffix = "-headless" if kind == "headless" else ""
    return f"orbist-{version}-{system}-{arch}{suffix}.{'zip' if system == 'windows' else 'tar.gz'}"


def sign(args, binary=None):
    binary = binary or args.binary
    if getattr(args, "test_signer", None):
        if args.version != PREVIEW:
            sys.exit(f"--test-signer only signs the {PREVIEW} preview")
        subprocess.run([args.test_signer, binary], check=True)
        return
    missing = [name for name in NEEDS[args.os] if not os.environ.get(name)]
    if missing:
        sys.exit("Cannot sign. Set " + ", ".join(missing))
    env = os.environ
    if args.os == "macos":
        subprocess.run(["codesign", "--force", "--options", "runtime", "--timestamp",
                        "--identifier", json.loads(IDENTITY.read_text())["desktop"],
                        "--sign", env["MACOS_SIGN_IDENTITY"], binary], check=True)
        upload = binary
        if binary.suffix != ".dmg":
            upload = binary.with_suffix(".notarize.zip")
            subprocess.run(["ditto", "-c", "-k", "--keepParent", binary, upload], check=True)
        subprocess.run(["xcrun", "notarytool", "submit", upload, "--wait",
                        "--key", env["APPLE_API_KEY_PATH"], "--key-id", env["APPLE_API_KEY_ID"],
                        "--issuer", env["APPLE_API_ISSUER_ID"]], check=True)
        subprocess.run(["codesign", "--verify", "--strict", binary], check=True)
        if binary.suffix in (".app", ".dmg"):
            subprocess.run(["xcrun", "stapler", "staple", binary], check=True)
        if upload != binary:
            upload.unlink()
    elif args.os == "windows":
        subprocess.run(["signtool", "sign", "/fd", "SHA256", "/tr", "http://timestamp.digicert.com",
                        "/td", "SHA256", "/f", env["WINDOWS_CERTIFICATE_PATH"],
                        "/p", env["WINDOWS_CERTIFICATE_PASSWORD"], binary], check=True)
        subprocess.run(["signtool", "verify", "/pa", binary], check=True)


def package_name(version, system, arch):
    extension = {"linux": "deb", "macos": "dmg", "windows": "exe"}[system]
    return f"orbist-{version}-{system}-{arch}.{extension}"


def deb_version(version):
    return version[1:].replace("-", "~")


def deb(args, stage, output):
    arch = "amd64" if args.arch == "x86_64" else "arm64"
    (stage / "DEBIAN").mkdir()
    (stage / "DEBIAN/control").write_text(
        f"Package: orbist\nVersion: {deb_version(args.version)}\nArchitecture: {arch}\n"
        "Maintainer: Orbist <noreply@github.com>\n"
        "Depends: libc6 (>= 2.31), libgcc-s1, libstdc++6, libfontconfig1, libfreetype6, "
        "libwayland-client0, libx11-xcb1, libxcb1, libxkbcommon0, libxkbcommon-x11-0\n"
        "Description: Orbist desktop application\n"
    )
    for source, destination in (
        (args.binary, LAYOUT["linux"]["binary"]),
        (PACKAGING / "linux/orbist.desktop", "share/" + LAYOUT["linux"]["desktop"]),
        (ROOT / "crates/desktop/assets/brand/app-icon.svg", "share/" + LAYOUT["linux"]["icon"]),
    ):
        path = stage / "usr" / destination
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, path)
        path.chmod(0o755 if source == args.binary else 0o644)
    subprocess.run(["dpkg-deb", "--root-owner-group", "-Zxz", "--build", stage, output], check=True)


def dmg(args, stage, output):
    image = stage / "image"
    app = image / LAYOUT["macos"]["bundle"]
    contents = app / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    (contents / "Resources").mkdir()
    shutil.copy(args.binary, app / LAYOUT["macos"]["executable"])
    version = args.version[1:].split("-")[0]
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": json.loads(IDENTITY.read_text())["desktop"],
        "CFBundleExecutable": "orbist",
        "CFBundleName": "Orbist",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "CFBundleIconFile": "Orbist.icns",
        "NSMicrophoneUsageDescription": "Orbist records your voice when you choose Talk to compose an ask.",
    }))
    icon = ROOT / "ios/Infinitary/InfinitaryApp/Assets.xcassets/AppIcon.appiconset/AppIcon.png"
    icons = stage / "Orbist.iconset"
    icons.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale, suffix in ((1, ""), (2, "@2x")):
            pixels = str(size * scale)
            subprocess.run(["sips", "-z", pixels, pixels, icon, "--out",
                            icons / f"icon_{size}x{size}{suffix}.png"], check=True)
    subprocess.run(["iconutil", "-c", "icns", icons, "-o", contents / "Resources/Orbist.icns"], check=True)
    if args.signed:
        sign(args, app)
    (image / "Applications").symlink_to("/Applications")
    # hdiutil can underestimate the image size ("No space left on device") and
    # intermittently fails with "Resource busy" on hosted macOS runners.
    staged = sum(path.lstat().st_size for path in image.rglob("*") if path.is_file() and not path.is_symlink())
    size = f"{staged * 3 // 2 // 2**20 + 64}m"
    for attempt in range(5):
        made = subprocess.run(["hdiutil", "create", "-volname", "Orbist", "-srcfolder", image,
                               "-size", size, "-format", "UDZO", "-ov", output])
        if made.returncode == 0:
            break
        if attempt == 4:
            raise subprocess.CalledProcessError(made.returncode, made.args)
        time.sleep(5 * (attempt + 1))
    if args.signed:
        sign(args, output)


def installer(args):
    args.out.mkdir(parents=True, exist_ok=True)
    output = args.out / package_name(args.version, args.os, args.arch)
    if args.os == "windows":
        arch = "x64compatible" if args.arch == "x86_64" else "arm64"
        subprocess.run(["iscc", f"/DArchitecture={arch}", f"/DVersion={args.version[1:]}",
                        f"/DBinary={args.binary.resolve()}", f"/O{args.out.resolve()}",
                        f"/F{output.stem}", PACKAGING / "windows/orbist.iss"], check=True)
        if args.signed:
            sign(args, output)
    else:
        with tempfile.TemporaryDirectory() as folder:
            stage = Path(folder)
            stage.chmod(0o755)
            (deb if args.os == "linux" else dmg)(args, stage, output)
    if not output.is_file():
        sys.exit(f"Missing installer: {output}")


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
    for run in (sign, archive, installer, artifacts):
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
            if run is installer:
                sub.add_argument("--signed", action="store_true")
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
