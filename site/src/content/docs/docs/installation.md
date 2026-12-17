---
title: Installation
description: Install a stable or nightly release of Orbist or build from source.
---

## Download a release

Choose a stable release or nightly prerelease on [GitHub Releases](https://github.com/orbister/orbist/releases). For desktop, choose `arm64` for Apple silicon or Windows and Linux on ARM, or `x86_64` for Intel and AMD. [Verify the download](#verify-a-download) and substitute its filename in the command.

- **Debian or Ubuntu** — Run `sudo apt install ./orbist.deb`, then `orbist --version`.
- **macOS** — Run `open orbist.dmg` and drag Orbist to Applications.
- **Windows** — Run the downloaded `.exe`. Launch Orbist from Start or run `orbist` in a new terminal.
- **Android 10 or later** — When a signed APK is available, open it on the phone and allow installation from that source if prompted, or use `adb install -r orbist.apk`. Android requires a matching signing key to update an existing installation.

Check the release notes for unsigned desktop builds. macOS may require right-clicking Orbist and choosing Open. Windows SmartScreen may warn about an unknown publisher.

Linux and macOS also offer desktop and headless `.tar.gz` archives. Windows offers a `.zip` archive.

## Build from source

Install Rust with rustfmt and Clippy, Git, Bash and Python 3. From a terminal run

```sh
git clone https://github.com/orbister/orbist.git
cd orbist
cargo build --locked --workspace
scripts/check
```

Run `target/debug/orbist` after building. Linux builds need the desktop libraries listed in the [CI workflow](https://github.com/orbister/orbist/blob/main/.github/workflows/ci.yml).

## Installers

Nightly prereleases are published; the first stable release is pending. Until then add `--channel nightly` (`-Channel nightly` on Windows) to the commands below. Desktop builds are unsigned for now.

### macOS, Linux and WSL

The Unix installer requires `curl`, `tar`, `awk` and either `sha256sum` or `shasum`. Older releases without `update-manifest.txt` also require `python3`. To install it, run the command for your system.

- Debian/Ubuntu — `sudo apt-get install -y python3`
- Fedora/RHEL — `sudo dnf install -y python3`
- Alpine — `sudo apk add python3`
- Arch — `sudo pacman -S --needed python`
- macOS — `brew install python`

In WSL, use the shell inside your Linux distribution.

```sh
curl -fsSL https://orbister.github.io/orbist/install.sh | sh
```

### Windows

Use PowerShell for the native Windows installation.

```powershell
irm https://orbister.github.io/orbist/install.ps1 | iex
```

### Options

The default [stable feed](https://orbister.github.io/orbist/updates/stable/update-manifest.json) offers stable releases only. Use `--channel nightly` for the [nightly feed](https://orbister.github.io/orbist/updates/nightly/update-manifest.json). It offers the highest eligible version across both [channels](../updates/), so a stable release supersedes its nightlies.

Pin a tag with `--version v1.2.3` or `--channel nightly --version v1.2.4-nightly.20261217.1`. Pins fetch the manifest directly from [GitHub Releases](https://github.com/orbister/orbist/releases), even when the feeds are unavailable. Older tags such as `--channel nightly --version v1.2.4-alpha.1` still work.

Pass `--headless` to skip the desktop and `--yes` to skip confirmation when no terminal is available. Unix installs to `~/.local/bin/orbist` by default. PowerShell uses `-Channel`, `-Version`, `-Headless` and `-Yes`.

For an always-on Unix machine, check that `curl`, `tar`, `awk` and either `sha256sum` or `shasum` are available, then run

```sh
curl -fsSL https://orbister.github.io/orbist/install.sh | sh -s -- --headless --yes
```

See [Headless](../headless/) for pairing and startup.

## Verify a download

Compare the full digest with the entry in `SHA256SUMS` from the same release. Replace `ARCHIVE` with the file name.

| Environment | Command |
| --- | --- |
| macOS | `shasum -a 256 ARCHIVE` |
| Linux or WSL | `sha256sum ARCHIVE` |
| PowerShell | `Get-FileHash ARCHIVE -Algorithm SHA256` |

The installer checks the archive’s SHA-256 against the manifest before extraction. To require signatures, install `minisign` and set `ORBIST_UPDATE_KEY` to the base64 public key from a trusted source. The installer then verifies both the manifest and the archive and keeps the installed copy if either signature is missing or invalid. Without a key, the checksum relies on trust in the manifest host.

## Mobile

Scan for the [mobile guide](../mobile/). TestFlight and Google Play testing are planned ahead of public App Store and Google Play releases.

<!-- mobile-qr -->


## Troubleshooting

If a download fails, check the release channel, version and architecture. A source-only release has no installer target. Keep the working copy and retry from a verified release. For service failures see [Headless](../headless/).

## Removal

Stop the service and quit Orbist. For packaged installs, use `sudo apt remove orbist`, move Orbist.app to Trash, or uninstall Orbist from Windows Settings. For archive installs, remove the installed executable from the chosen prefix and undo any PATH entry you added for it. Keep your state directory until you have backed up the projects and revoked the machine.
