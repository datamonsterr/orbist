# Orbist release plan

[Product case N08](product.md#n08) covers distribution and upgrades. This checkout includes [native iOS and Android apps and a Rust companion](mobile.md). The headless node has a signed updater that stays idle until it is given a manifest and a key.

Keep Infinitary's reviewed change ledger, explicit exclusions, per-release pins, staged store testing, crew drain and channel protections. Orbist uses one Python 3 standard-library generator for every audience. One Astro site serves the landing page and docs. Verified installers cover desktop and headless machines. Automatic installation requires a separate opt-in.

Track [N08 edge cases](edge-cases/n08.md) against [lane C](engine-plan.md#lane-c--native-execution-recovery-and-distribution). E01–E04 use the [release CLI tests](../scripts/release_notes_test.py). E05–E17 and E34 require platform evidence. E18–E33 and E35 are [updater journeys](../crates/sim/tests/n08_updates.rs) for consent, verification, crew drain, restart, rollback, fleet placement and notices. The [release host](../crates/engine/tests/n08_release_host.rs) and the [headless schedule](../crates/headless/tests/update.rs) exercise download, signature checks and the swap against a local release with test keys.

## Ship a nightly or promote to stable

Follow [ADR 0017](adr/0017-release-channels.md) and the [release skill](../.agents/skills/release/SKILL.md). Keep reviewed changes and exclusions in [the ledger](../release-notes/changes/). A committed [pin](../release-notes/releases/README.md) wins. Otherwise CI attaches `release-entries.json` with unpublished IDs. Stable includes everything since the previous stable, including changes already in nightlies.

1. Check CI on the exact `main` commit. For a rehearsal dispatch [Desktop and source release](../.github/workflows/release.yml) with `dry_run=true`. Inspect its artifacts with `sha256sum --check SHA256SUMS`.
2. [Nightly](../.github/workflows/nightly.yml) runs at 02:00 UTC or via `gh workflow run nightly.yml --ref main`. It skips unchanged commits, requires green CI, and tags the next patch (initially `v0.1.0`) with `-nightly.YYYYMMDD.N`. N starts at 1 each UTC day. GitHub marks it as a prerelease.
3. To ship a tested nightly, use `gh workflow run promote.yml --ref main -f nightly_tag=v0.1.0-nightly.20261217.1 -f bump=auto` with your tag. Omit the tag for newest. [Promotion](../.github/workflows/promote.yml) rebuilds that exact commit as the nightly's base version by default. Explicit patch, minor and major bumps use the last stable tag. Existing or older stable versions are refused.
4. Watch with `gh run watch --exit-status`. Approve environment deployments as required. Verify GitHub assets, the stable latest marker and Pages feeds. Retry failed jobs on the original run. Never move tags.

The reusable workflow stamps Cargo manifests and lock records only in build checkouts. Run [release-setup](../scripts/release-setup) once to create the `nightly` and `release` environments and the minisign update key, then commit `packaging/minisign.pub` so builds embed it. The [runner policy](development.md#desktop-and-source-releases) needs no generic runner variables.

The [identity file](../packaging/release-identity.json) records public identifiers. The release workflow builds Linux, macOS and Windows for x86_64 and arm64. [package.py](../scripts/package.py) signs and notarizes macOS as `dev.orbist.desktop`, signs Windows, archives only the executable and computes digests after signing, with [tests](../scripts/package_test.py) that use a fake signer accepted only for the `v0.0.0` preview. Dry runs build unsigned desktop assets, skip Android and never publish.

### GitHub release downloads

Stable and nightly releases include source and these packages. Choose x86_64 or arm64 for desktop and substitute the downloaded filename below.

- Linux ships a Debian package and desktop and headless `.tar.gz` archives. Run `sudo apt install ./orbist.deb` then `orbist --version`. Nightly package versions use `~nightly.YYYYMMDD.N` to sort below stable.
- macOS ships a disk image and desktop and headless `.tar.gz` archives. Run `open orbist.dmg` and drag Orbist to Applications.
- Windows ships an Inno Setup installer and a `.zip` archive. Run `.\orbist.exe` to install under `%LOCALAPPDATA%\Programs\Orbist` with a Start menu shortcut and user PATH entry.
- Android ships `orbist-<tag>-android.apk` when all four [upload key secrets](../packaging/play-store/README.md) are set at repository level. Sideload with `adb install -r orbist.apk`. The workflow signs and verifies the release APK with apksigner. Missing credentials produce a warning and skip the APK. Google Play credentials are unnecessary.

`SHA256SUMS` covers every package, archive and both update manifests. The manifests list only executable archives.

### Update signing

Orbist verifies release signatures itself. Generate one minisign key pair with `minisign -G`, store the secret key file and its password as the `MINISIGN_SECRET_KEY` and `MINISIGN_PASSWORD` repository secrets, and give headless nodes the public key with `--update-key` or `ORBIST_UPDATE_KEY` together with `--update-manifest`. The publish job then signs both manifest files, every archive and every installer. Without the secrets no signatures are published and the updater installs nothing. A node checks every `--update-interval` seconds and installs only with `--update-automatic`.

### What signing needs from the owner

Protect release tags and restrict deployments to `main`. Configure required reviewers on `release` for stable publication. Leave `nightly` without required reviewers for scheduled builds. Before setting the repository variable `DESKTOP_SIGNING=true`, configure these secrets in both environments. This signs Windows executables and installers and signs, notarizes and staples the macOS app and disk image. With signing off, both channels still publish desktop assets with an unsigned build notice.

Current status: [scripts/release-setup](../scripts/release-setup) has been run (`packaging/minisign.pub` is committed) and [v0.1.0-nightly.20261217.3](https://github.com/orbister/orbist/releases/tag/v0.1.0-nightly.20261217.3) (workflow run `50050526976`) published all six desktop targets (Linux, macOS and Windows on x86_64 and arm64) plus four headless archives with `SHA256SUMS` and `.minisig` signatures. OS-level code signing (`DESKTOP_SIGNING=true` for Apple Developer ID / notarization and Windows Authenticode) is still off, so desktop binaries carry the unsigned build notice. App Store and Google Play listings do not exist yet; [store-listings.json](../packaging/store-listings.json) stays `{ "ios": null, "android": null }` and the site displays the readable unavailable fallback until store approval.

| Secret | Value | Account |
| --- | --- | --- |
| `MACOS_CERTIFICATE_BASE64`, `MACOS_CERTIFICATE_PASSWORD` | Developer ID Application certificate and its p12 password | Apple Developer Program |
| `MACOS_SIGN_IDENTITY` | Certificate common name | Apple Developer Program |
| `APPLE_API_KEY_BASE64`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER_ID` | App Store Connect API key for notarization | Apple Developer Program |
| `WINDOWS_CERTIFICATE_BASE64`, `WINDOWS_CERTIFICATE_PASSWORD` | Code-signing pfx | Certificate authority |

Many authorities now issue keys that cannot be exported as a pfx. Such a certificate needs a cloud signing step such as Azure Trusted Signing in place of the pfx one.

Mobile uploads need the Apple and Android secrets listed in the [App Store](../packaging/app-store/README.md) and [Play](../packaging/play-store/README.md) guides, a `mobile-release` environment, a Google Play developer account, and the `ios/` and `android/` projects. After a store approves an app, record its HTTPS listing in [store-listings.json](../packaging/store-listings.json). The site shows a code only for a [valid listing](../site/stores.test.mjs) and otherwise says the download is pending.

## Pillar 1 · Public entry point

[Pages CI](../.github/workflows/pages.yml) targets https://orbister.github.io/orbist with GitHub Actions as the Pages source. The in-repository `site/` contains the Astro landing page and Starlight documentation. It deploys from `main` and after every release. The landing page should show what Global and project first mates do, a real preview, supported platforms, status and links to installation, mobile and docs. Until binaries exist, lead with source and prerequisites.

PRs build without deploy permissions. Each published release, main push or manual dispatch deploys the same static artifact via the github-pages environment. The site pins pnpm via `packageManager` in `site/package.json` and includes its lockfile. For a custom domain configure DNS, Pages and HTTPS, set `SITE_URL` to the new origin and `SITE_BASE=/`, update the identity base URL and regenerate public links and QR codes. Test both root and nested navigation.

## Pillar 2 · Documentation

Use Astro for the landing route and Starlight under `/docs/`, sharing navigation, branding, search and base-aware links. Include principles and consent, headless enrollment and service recovery, effective settings per machine, installation and removal, phone pairing, channels and update recovery. Distinguish planned features on every relevant page. Link to troubleshooting from each install path.

Pages downloads published pins via the GitHub API and rebuilds `CHANGELOG.md` and What's New from those pins and the ledger. It copies each feed's JSON, text and available minisign signatures unchanged. This generated page includes unpublished work separately from version history. Keep ledger IDs stable so highlights, changelog and store notes refer to the same change. Check deep links and accessibility at the deployed base.

## Pillar 3 · Installation and phones

After the first Pages deployment from `main`, its public copies of [install.sh](../packaging/install/install.sh) and [install.ps1](../packaging/install/install.ps1) will support these commands. Review the scripts before granting execution. For non-interactive automation, pipe to `sh -s -- --yes` or invoke the downloaded PowerShell script with `-Yes`. Today run the local files with `--dry-run` or `-DryRun`. For a library build clone the repository, enter it and run `cargo build --locked --workspace`.

The installer on macOS, Linux and WSL requires `curl`, Python 3 and either `sha256sum` or `shasum`. If Python 3 is missing, run the command for your system.

- Debian/Ubuntu — `sudo apt-get install -y python3`
- Fedora/RHEL — `sudo dnf install -y python3`
- Alpine — `sudo apk add python3`
- Arch — `sudo pacman -S --needed python`
- macOS — `brew install python`

```sh
curl -fsSL https://orbister.github.io/orbist/install.sh | sh
curl -fsSL https://orbister.github.io/orbist/install.sh | sh -s -- --headless
```

Windows requires PowerShell 5.1+.

```powershell
irm https://orbister.github.io/orbist/install.ps1 | iex
```

Add the prefix's bin directory to PATH. Defaults are `~/.local` and `%LOCALAPPDATA%\Orbist`. On Unix, `--headless` selects a separate archive containing the standalone service as `orbist`. Headless mode prints startup instructions including a Linux systemd user service. Pair separately using [N02](product.md#n02).

Stable uses `https://orbister.github.io/orbist/updates/stable/update-manifest.json`. In a terminal the installers ask for a channel, with stable as the default. Unattended installs use stable unless a channel is passed. Use `--channel nightly` or `-Channel nightly` for the highest version on either channel, including promoted stable releases. Pin directly from GitHub release assets with `--version v1.0.0` or `--channel nightly --version v1.0.1-nightly.20261217.1`. Older alpha tags remain readable. PowerShell accepts `-Version`, `-Headless`, `-Prefix`, `-BaseUrl`, `-TrustedHome`, `-Profile`, `-NoInstallTools`, `-EnrollHome` and `-Pin`. The base URL overrides the site root or, for pins, the releases root. `ORBIST_MANIFEST_URL` selects an exact trusted manifest. Installers check SHA-256 and, with `ORBIST_UPDATE_KEY` set to the base64 public key, require minisign signatures on both metadata and archive. With `--trusted-home` / `-TrustedHome`, `--profile` / `-Profile` reconciles the selected profile and provisions approved coding tools unless `--no-install-tools` / `-NoInstallTools` is passed or dependencies are declined interactively; declining leaves the binary installed and prints a separate `Pending approval:` line with the remaining command, while checksum, signature and pin errors report `Verification failed:`.

Publish one QR per verified App Store and Google Play listing with a readable HTTPS fallback. Keep previews labeled unavailable until store approval. Never embed pairing credentials. Test both camera paths, wrong OS and a desktop browser.

[Mobile iOS](../.github/workflows/mobile-ios.yml) and [Mobile Android](../.github/workflows/mobile-android.yml) test native changes without store credentials. Manual runs and `ios-v*` or `android-v*` tags produce unsigned artifacts by default. Android also supports optional main-only signing through its separate `android-signing` environment. Neither workflow publishes to stores.

[Mobile release](../.github/workflows/mobile-release.yml) runs only on manual dispatch or `mobile-v*` tag pushes. Protect release refs and use trusted runners. Manual `dry_run=true` (default) checks selected projects, root Bundler files and secret presence and previews notes without signing or uploading. Missing prerequisites block all selected uploads on real runs. Each platform reruns its native tests before signing. Both use Ruby 3.3 and the root Fastlane bundle.

Live `mobile-vX.Y.Z` runs use version `X.Y.Z` and require `release-notes/releases/vX.Y.Z.json`. Tag pushes target both internal test tracks. Dry runs work on any branch. Live branch runs require protected `main` and an internal or TestFlight track. Live tags also require protection. Branch dispatch uses `0.0.<run number>` and unpublished notes. The workflow run number sets the iOS build number and Android version code. Check both exceed previous uploads. Dispatch a fresh run on the same tag for subsequent tracks with `dry_run=false`. Reruns reuse build numbers and cannot upload. Beta and production dispatches require tester sign-off and an earlier successful same-tag, same-commit run ID for every selected platform. Beta accepts internal or TestFlight evidence. Production requires beta evidence. Set `MOBILE_ROLLOUT_PAUSED=true` after a crash regression to block live dispatches during review. Production requires manual dispatch on a `mobile-vX.Y.Z` tag so notes and version are pinned.

- **iOS** · Xcode 27.1 signs `dev.orbist.ios` and its widget and notification extensions. Fastlane pilot targets TestFlight for all test tracks. Deliver submits production for review. See [Apple signing secrets and metadata](../packaging/app-store/README.md).
- **Android** · Gradle signs the `dev.orbist.android` bundle. Fastlane supply maps `internal` and `testflight` to internal testing, `beta` to the configured beta track and `production` to full rollout. See [Play signing secrets and metadata](../packaging/play-store/README.md).

The pipeline injects `store-notes --max-chars 500` into TestFlight, Apple release_notes.txt and Play changelogs/default.txt. Review shortened text before dispatch. Require test evidence and approval before production. Track crashes and pause rollout on regressions.

## Pillar 4 · In-app updates and What's changed

The [generator](../scripts/release-notes.py) emits UTF-8 JSON. Schema version 1 uses these fields.

| Field | Contract |
| --- | --- |
| schemaVersion | Integer 1. Refuse unknown schemas. |
| version, channel | Tagged version and stable or nightly. Compare numeric components and prerelease rank. |
| publishedAt, minSupportedVersion | UTC timestamp and lowest supported starting version. Foundation uses v0.0.0. Older clients need guided migration. |
| releaseNotesUrl | HTTPS What's New page under the public base. |
| changes, highlights | Full selected ledger entries and ordered highlighted entry IDs, lowest rank first. |
| artifacts | Array of unique OS, architecture and kind combinations, empty for source only. |

Pass an array like this to `manifest --artifacts-json PATH` for each build. Use macos, linux or windows with x86_64 or arm64. Set `kind` to `desktop` (default for older manifests) or `headless` (Linux and macOS). Each HTTPS archive contains orbist (tar.gz) or orbist.exe (ZIP). Replace the example digest and URL with real build outputs.

```json
[{"os":"linux","arch":"arm64","url":"https://example.org/orbist.tar.gz","sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}]
```

The updater uses `update-manifest.json` as its authority. The release passes `--sidecar-out dist/update-manifest.txt` to the same `manifest` command to derive an ASCII installer sidecar from the validated data.

```text
orbist-manifest 1 <channel> <version>
<os> <arch> <kind> <sha256> <url>
```

Each line ends with LF. Fields use single spaces with no trailing whitespace. One line per artifact follows JSON order, including Windows. Omitted kinds become `desktop`. Digests use 64 lowercase hexadecimal characters and URLs use HTTPS. Source-only releases contain only the header. Both files appear in `SHA256SUMS`. When signing is configured, minisign produces a separate `.minisig` for each file.

`idle -> checking -> available -> downloading -> verifying -> draining -> staged -> restarting`

Settings offers Check now, Update now and a separate automatic-install toggle, off by default. Record channel and install owner per machine. Stable ignores prereleases. Never install an equal or lower version, including on channel switch. Wait for stable to catch up. Show the owning package manager's command, such as `brew upgrade orbist` or `winget upgrade --id <registered-id>`, only for confirmed managed installs. Never overwrite those files. Phones follow store updates.

Verify provenance, digest, target, space and compatibility before interrupting work. Stop new assignments, let active attempts finish or reach durable checkpoints and flush approvals and effects. Defer on timeout, cancellation, uncertain effects or lost quorum. Restore admission on cancellation. Preserve a backup of the executable and compatible data, persist the stage and atomically swap on restart. Health-check the new process before resuming. A failed restart restores the last known good pair as transaction recovery, blocks retry loops and reports recovery steps. Never open newer records with an unsafe older reader.

Before a coordinator can write the N06 `WaitingOnUser` run state, upgrade all standby readers and clients that read saved run lists. Older readers reject the entire list on an unknown state. Keep incompatible standbys out of promotion and restore compatible data before rolling back to an older reader. Current readers treat unknown run states as failed and hold them for review.

The active coordinator proposes an exact version and channel to authorized workers. Each verifies independently. Roll one machine at a time while preserving [N05](product.md#n05) authority and quorum. Gate placement on a fresh authenticated version match. Recheck offline peers on return and show mismatches, refusal or manual upgrade instructions. Never force a newer worker backward.

Headless does this on its update schedule. A coordinator with standbys that runs `--update-automatic` rolls an available release onto its standbys and witness, waits for each to return with the new version, then installs itself. A member accepts only from the coordinator it follows, only with its own `--update-automatic`, and verifies the release against its own `--update-manifest` feed. The coordinator installs itself only when the other voters keep quorum without it. A two-machine fleet can restart neither machine without losing quorum, so it is never rolled automatically: both keep their version and the rollout names each with the reason. Upgrade it by stopping both, replacing both and starting the coordinator first. This trades automatic updates for [N05](product.md#n05) authority.

Paired workers follow the coordinator. A coordinator with `--update-automatic` orders each worker to its own version over the device session, after it has installed that version itself, and asks again on each update check, at most every five minutes, until the worker reports a match. A worker installs from its own feed and only with its own `--update-automatic`; otherwise the coordinator names it for manual upgrade. A worker gets no new work while such an order is unmatched. A worker is never downgraded.

After healthy restart, compare the previous successful version with the installed version. Show one accessible, dismissible What's changed card per profile and version. Include version, channel, ordered highlight titles and bodies, docs links and a full What's New action. Fall back to a summary when highlights are empty. Persist seen state across restarts, keep history in Settings and suppress the card on fresh installation, failure or rollback.

### Desktop update journeys

The [Unix desktop journey](../crates/desktop/src/updates/journey.rs) uses loopback HTTP, throwaway minisign keys, temporary executables and a temporary journal. It covers the restart offer, rejection of a forged archive signature, restoration after a failed health probe, admission and persisted dismissal. The [Devices tests](../crates/desktop/tests/live_devices.rs) exercise waiting and mismatched workers. Compare the [update board](../design/gpui-redesign/canvas/Stg-Updates.dc.html) with the [preview](../design/gpui-redesign/orbist.html) under Settings → General. Append `?update=failed` or `?update=rollback` to preview recovery.

On disposable Windows, macOS and Linux hosts, verify the running process can replace and relaunch itself, including interruption between staging and restart. Force a failed probe and check the previous version resumes work without another automatic attempt. Verify package ownership and missing-key cases with automatic installation enabled. With reduced motion and Narrator, VoiceOver or Orca, tab through channel, automatic installation, check, notes, install, Later, restart and dismissal. Confirm screen readers announce the outcome, version and highlights, focus returns after dismissal, and only Settings history remains after relaunch. Verify each documentation link and the full notes.

## Milestone tracker

- [x] M1 · Foundation tooling and site build. Ledger, CLI tests, source release, installer scripts, Pages workflow, mobile readiness checks and in-repository Astro/Starlight build.
- [x] M1 · Automated nightly, stable promotion, release pins and channel feeds.
- [x] M1 · Deploy the site from `main` and verify live navigation and installer URLs. First nightly [v0.1.0-nightly.20261217.3](https://github.com/orbister/orbist/releases/tag/v0.1.0-nightly.20261217.3) published with verified checksums, signatures and nightly feed, then promoted to stable [v0.1.0](https://github.com/orbister/orbist/releases/tag/v0.1.0) with a signed stable feed.
- [ ] M2 · Add GPUI desktop and headless crates, signed archives and clean-machine install tests on every target, including checksum failure and WSL.
- [ ] M3 · Supply native projects, metadata and credentials. Verify TestFlight and Internal, Closed and production releases, then publish and scan QR links.
- [ ] M4 · Complete the native desktop update journeys above, busy crew drain, interrupted migration and offline fleet convergence on real hosts.
