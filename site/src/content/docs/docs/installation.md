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

The installers ask for a channel and default to the latest stable release. Pass `--channel stable` or `--channel nightly` (`-Channel` on Windows) to skip the question. Desktop builds are unsigned for now.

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

The Linux desktop installer checks the staged binary with `--version` before replacing Orbist. If libraries are missing, run the suggested package command or use `--headless` on servers. Desktop installs add an application menu entry and icon except on WSL without a display.

When the install directory is missing from `PATH`, the Unix installer offers to update bash, zsh or fish. Pass `--modify-path` to accept or `--no-modify-path` to decline. With `--yes` or no terminal it prints the command and leaves shell files alone. Preview with `--dry-run`. `orbist uninstall` removes the marked block and unchanged menu files.

The menu entry lives in `applications/orbist.desktop` and the icon in `icons/hicolor/scalable/apps/orbist.svg` under `$XDG_DATA_HOME` (default `~/.local/share`). Shell setup appends one marked block to `~/.bashrc`, `$ZDOTDIR/.zshrc` (default `~/.zshrc`) or `fish/conf.d/orbist.fish` under `$XDG_CONFIG_HOME` (default `~/.config`). Symlinked profiles are skipped. For manual removal delete only the block between the Orbist PATH markers.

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

Back up anything you need and revoke the machine before deleting its local identity. In **Settings → General → Start over**, choose **Reset Orbist…** to keep the app or **Uninstall Orbist…** to remove it too. Review the scope and confirm. Orbist quits before removing local data.

From a terminal, quit the desktop and preview the operation first.

```sh
orbist clean --dry-run
orbist uninstall --dry-run
```

Omit `--dry-run` to review the list and confirm. Use `--yes` for unattended removal. A package-managed installation prints the command to run separately. Local cleanup does not erase remote copies, projects, Git checkouts or provider logins.

### Manual removal

Quit the desktop and stop any foreground nodes. Remove only Orbist-owned files. If you set `ORBIST_DATA_DIR`, `--state` or custom trace and lease locations, inspect those locations first. Never delete a shared parent directory. Keep `~/.codex`, `~/.claude`, `~/.gemini` and project folders.

- **Linux and WSL** — If installed, run `systemctl --user disable --now orbist.service` and remove `systemd/user/orbist.service` and `autostart/orbist.desktop` under `$XDG_CONFIG_HOME` (default `~/.config`). Remove `orbist` under `$XDG_DATA_HOME` (default `~/.local/share`). Delete entries for service `orbist` in Passwords and Keys. For Debian packages run `sudo apt remove orbist`. For a direct install delete the installed `~/.local/bin/orbist`, custom prefix binary or Orbist AppImage, plus any `applications/orbist.desktop` and `icons/hicolor/scalable/apps/orbist.svg` under the data home.
- **macOS** — If installed, run `launchctl unload ~/Library/LaunchAgents/dev.orbist.service.plist` and delete that plist. Remove `~/Library/Application Support/Orbist` and the `orbist` service entries in Keychain Access. Move Orbist.app to Trash or delete the archive binary from the selected prefix (default `~/.local/bin/orbist`).
- **Windows** — End and delete the Orbist task in Task Scheduler. Remove `%APPDATA%\Orbist` and Orbist generic credentials in Credential Manager. Use **Settings → Apps → Installed apps → Orbist → Uninstall** for the installer version. For the PowerShell archive remove `%LOCALAPPDATA%\Orbist\bin\orbist.exe` or the selected prefix binary.

On every platform remove only `.orbist/traces` and `.orbist/checkout-leases` under your user home. For headless nodes remove the `orbist/coordinator` and `orbist/worker` directories under `XDG_STATE_HOME`, otherwise `$HOME/.local/state` or `%LOCALAPPDATA%` when HOME is unset. Undo any PATH entry you added manually.
