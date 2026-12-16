---
title: Installation
description: Build the Foundation libraries and preview the planned installation commands.
---

## Build from source today

Install Rust with rustfmt and Clippy, Git, Bash and Python 3. From a terminal run

```sh
git clone https://github.com/datamonsterr/orbist.git
cd orbist
cargo build --locked --workspace
scripts/check
```

Run `target/debug/orbist` after building. Linux builds need the desktop libraries listed in the [CI workflow](https://github.com/datamonsterr/orbist/blob/main/.github/workflows/ci.yml).

## Planned installers

**Preview only.** Wait for signed releases and published installers before running these commands.

### macOS, Linux and WSL

The Unix installer requires `curl`, `tar`, `awk` and either `sha256sum` or `shasum`. Older releases without `update-manifest.txt` also require `python3`. To install it, run the command for your system.

- Debian/Ubuntu — `sudo apt-get install -y python3`
- Fedora/RHEL — `sudo dnf install -y python3`
- Alpine — `sudo apk add python3`
- Arch — `sudo pacman -S --needed python`
- macOS — `brew install python`

In WSL, use the shell inside your Linux distribution.

```sh
curl -fsSL https://datamonsterr.github.io/orbist/install.sh | sh
```

### Windows

Use PowerShell for the native Windows installation.

```powershell
irm https://datamonsterr.github.io/orbist/install.ps1 | iex
```

### Options

Pass `--headless` to skip the desktop, `--yes` to skip confirmation (required when no terminal is available, such as CI or SSH without a TTY), and `--channel stable` or `--channel alpha` to select an [update channel](../updates/). Alpha needs an explicit version such as `--channel alpha --version v1.1.0-alpha.1`. On Unix, `install.sh` installs to `~/.local/bin/orbist` by default. PowerShell uses `-Channel`, `-Version`, `-Headless` and `-Yes`.

For an always-on Unix machine, check that `curl`, `tar`, `awk` and either `sha256sum` or `shasum` are available, then run

```sh
curl -fsSL https://datamonsterr.github.io/orbist/install.sh | sh -s -- --headless --yes
```

See [Headless](../headless/) for pairing and startup.

## Verify a source archive

Manual and version-tag builds in GitHub Actions produce a source archive and SHA-256 checksums. Compare the full digest with its entry from the same run. Replace `ARCHIVE` with the file name.

| Environment | Command |
| --- | --- |
| macOS | `shasum -a 256 ARCHIVE` |
| Linux or WSL | `sha256sum ARCHIVE` |
| PowerShell | `Get-FileHash ARCHIVE -Algorithm SHA256` |

The planned installer checks the archive against the manifest before extraction and keeps the installed copy on failure. Discard a mismatch. A matching digest checks file integrity. App signing is separate.

## Mobile

Scan for the [mobile guide](../mobile/). TestFlight and Google Play testing are planned ahead of public App Store and Google Play releases.

<!-- mobile-qr -->


## Troubleshooting

If a download fails, check the release channel, version and architecture. A source-only release has no installer target. Keep the working copy and retry from a verified release. For service failures see [Headless](../headless/).

## Removal

Stop the service and quit Orbist. Remove the installed executable from the chosen prefix and undo any PATH entry you added for it. Keep your state directory until you have backed up the projects and revoked the machine.
