# Orbist release plan

[Product case N08](product.md#n08) covers distribution and upgrades. Foundation releases contain Rust library source. There is no desktop executable, native phone app, deployed site or running updater in this checkout.

Keep Infinitary's reviewed change ledger, explicit exclusions, per-release pins, staged store testing, crew drain and channel protections. Orbist uses one Python 3 standard-library generator for every audience. One Astro site serves the landing page and docs. Verified installers cover desktop and headless machines. Automatic installation requires a separate opt-in.

## Release a source snapshot

1. Add user-visible changes and reasoned exclusions to [the ledger](../release-notes/changes/). Follow the [pinning rules](../release-notes/releases/README.md) and commit the tag's immutable entry list. Regenerate `CHANGELOG.md` and review the store preview.
2. Run `scripts/check`. Dispatch [Desktop and source release](../.github/workflows/release.yml) with `dry_run=true`. Branch previews use `v0.0.0`. Inspect the generated notes, manifest and archive. Verify with `sha256sum --check SHA256SUMS` in the downloaded artifact directory.
3. Push a reviewed `vX.Y.Z` tag for stable or `vX.Y.Z-alpha.N` for an alpha prerelease. A manual real run also needs a tag and matching channel. The workflow verifies the archive and publishes GitHub Release notes, source, manifest and checksums using the publish job's write token. Never move a published tag. Fix forward with a new version.

The [identity file](../packaging/release-identity.json) records public identifiers. Reserve `dev.orbist.desktop` for signed desktop builds. The future matrix must sign and notarize macOS, sign Windows, and package Linux for both architectures. Compute digests after signing. Add the final archives to the release and checksum list before exposing their URLs.

## Pillar 1 · Public entry point

[Pages CI](../.github/workflows/pages.yml) targets https://datamonsterr.github.io/orbist with GitHub Actions as the Pages source. The in-repository `site/` contains the Astro landing page and Starlight documentation. Its first deployment to GitHub Pages from `main` is still pending. The landing page should show what Global and project first mates do, a real preview, supported platforms, status and links to installation, mobile and docs. Until binaries exist, lead with source and prerequisites.

PRs build without deploy permissions. A main push or manual dispatch deploys the same static artifact via the github-pages environment. Missing `site/` skips deployment. A partial site must fail its build. Pin pnpm in `site/package.json` via `packageManager` and commit its lockfile. For a custom domain configure DNS, Pages and HTTPS, set `SITE_URL` to the new origin and `SITE_BASE=/`, update the identity base URL and regenerate public links and QR codes. Test both root and nested navigation.

## Pillar 2 · Documentation

Use Astro for the landing route and Starlight under `/docs/`, sharing navigation, branding, search and base-aware links. Include principles and consent, headless enrollment and service recovery, effective settings per machine, installation and removal, phone pairing, channels and update recovery. Distinguish planned features on every relevant page. Link to troubleshooting from each install path.

CI runs `scripts/release-notes.py whats-new-md --out site/src/content/docs/docs/whats-new.md` before building. This generated page includes unpublished work separately from version history. Keep ledger IDs stable so highlights, changelog and store notes refer to the same change. Check deep links and accessibility at the deployed base.

## Pillar 3 · Installation and phones

After the first Pages deployment from `main`, its public copies of [install.sh](../packaging/install/install.sh) and [install.ps1](../packaging/install/install.ps1) will support these commands. Review the scripts before granting execution. `--yes` and `-Yes` skip confirmation prompts for automation; use them only when the install is intentional. Today run the local files with `--dry-run` or `-DryRun`. For a library build clone the repository, enter it and run `cargo build --locked --workspace`.

```sh
curl -fsSL https://datamonsterr.github.io/orbist/install.sh | sh -s -- --yes
curl -fsSL https://datamonsterr.github.io/orbist/install.sh | sh -s -- --headless
```

```powershell
irm https://datamonsterr.github.io/orbist/install.ps1 | iex
```

macOS, Linux and WSL require curl, Python 3 and sha256sum or shasum. Windows requires PowerShell 5.1+. Add the prefix's bin directory to PATH. Defaults are `~/.local` and `%LOCALAPPDATA%\Orbist`. Headless mode prints startup instructions including a Linux systemd user service. Pair separately using [N02](product.md#n02).

Stable resolves GitHub Releases `latest/download/update-manifest.json`. Pin with `--version v1.0.0` or `--channel alpha --version v1.1.0-alpha.1` under `download/<tag>/`. PowerShell uses `-Channel`, `-Version`, `-Headless`, `-Prefix` and `-BaseUrl`. Installer `--base-url` replaces the GitHub releases root. `ORBIST_MANIFEST_URL` selects an exact trusted manifest, including a local `file://` fixture. Verify SHA-256 before extracting the single executable. A digest relies on trust in the manifest host. Require signed metadata and platform signature checks before automatic upgrades.

Publish one QR per verified App Store and Google Play listing with a readable HTTPS fallback. Keep previews labeled unavailable until store approval. Never embed pairing credentials. Test both camera paths, wrong OS and a desktop browser.

[Mobile release](../.github/workflows/mobile-release.yml) checks projects and secret presence for selected platforms. A dry run reports gaps without signing. A real run blocks before either upload if prerequisites are missing. Protect release refs, restrict signing credentials and rotate revoked keys. Tags `mobile-vX.Y.Z` use matching desktop ledger pins and start both test tracks. Dispatch on that tag for subsequent tracks. Use increasing build numbers for new uploads.

- **iOS** · Register `dev.orbist.ios`, configure Xcode and an Apple Distribution identity. Fastlane gym exports the IPA, pilot sends TestFlight notes and deliver submits production metadata for review. Test tracks map to TestFlight. Store `IOS_CERTIFICATE_BASE64`, `IOS_CERTIFICATE_PASSWORD`, `IOS_PROFILE_BASE64` and `APP_STORE_CONNECT_API_KEY_BASE64`. See [Apple metadata](../packaging/app-store/README.md).
- **Android** · Register `dev.orbist.android` and enroll in Play App Signing. Gradle signs an AAB with the upload key. Fastlane supply targets Internal, Closed (configure the beta track) then Production after tester sign-off. Testflight maps to internal. Store `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` and `GOOGLE_PLAY_JSON_BASE64`. See [Play metadata](../packaging/play-store/README.md).

The pipeline injects `store-notes --max-chars 500` into TestFlight, Apple release_notes.txt and Play changelogs/default.txt. Review shortened text before dispatch. Require test evidence and approval before production. Track crashes and pause rollout on regressions.

## Pillar 4 · In-app updates and What's changed

The [generator](../scripts/release-notes.py) emits UTF-8 JSON. Schema version 1 uses these fields.

| Field | Contract |
| --- | --- |
| schemaVersion | Integer 1. Refuse unknown schemas. |
| version, channel | Tagged version and stable or alpha. Compare numeric components and prerelease rank. |
| publishedAt, minSupportedVersion | UTC timestamp and lowest supported starting version. Foundation uses v0.0.0. Older clients need guided migration. |
| releaseNotesUrl | HTTPS What's New page under the public base. |
| changes, highlights | Full selected ledger entries and ordered highlighted entry IDs, lowest rank first. |
| artifacts | Array of unique OS and architecture pairs, empty for source only. |

Pass an array like this to `manifest --artifacts-json PATH` once binaries exist. Use macos, linux or windows with x86_64 or arm64. Each HTTPS archive contains orbist (tar.gz) or orbist.exe (ZIP). Replace the example digest and URL with real build outputs.

```json
[{"os":"linux","arch":"arm64","url":"https://example.org/orbist.tar.gz","sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}]
```

`idle -> checking -> available -> downloading -> verifying -> draining -> staged -> restarting`

Settings offers Check now, Update now and a separate automatic-install toggle, off by default. Record channel and install owner per machine. Stable ignores prereleases. Never install an equal or lower version, including on channel switch. Wait for stable to catch up. Show the owning package manager's command, such as `brew upgrade orbist` or `winget upgrade --id <registered-id>`, only for confirmed managed installs. Never overwrite those files. Phones follow store updates.

Verify provenance, digest, target, space and compatibility before interrupting work. Stop new assignments, let active attempts finish or reach durable checkpoints and flush approvals and effects. Defer on timeout, cancellation, uncertain effects or lost quorum. Restore admission on cancellation. Preserve a backup of the executable and compatible data, persist the stage and atomically swap on restart. Health-check the new process before resuming. A failed restart restores the last known good pair as transaction recovery, blocks retry loops and reports recovery steps. Never open newer records with an unsafe older reader.

The active coordinator proposes an exact version and channel to authorized workers. Each verifies independently. Roll one machine at a time while preserving [N05](product.md#n05) authority and quorum. Gate placement on a fresh authenticated version match. Recheck offline peers on return and show mismatches, refusal or manual upgrade instructions. Never force a newer worker backward.

After healthy restart, compare the previous successful version with the installed version. Show one accessible, dismissible What's changed card per profile and version. Include version, channel, ordered highlight titles and bodies, docs links and a full What's New action. Fall back to a summary when highlights are empty. Persist seen state across restarts, keep history in Settings and suppress the card on fresh installation, failure or rollback.

## Milestone tracker

- [x] M1 · Foundation tooling and site build. Ledger, CLI tests, source release, installer scripts, Pages workflow, mobile readiness checks and in-repository Astro/Starlight build.
- [ ] M1 · Deploy the site from `main`; verify live navigation and installer URLs. Rehearse a tagged release and inspect checksums.
- [ ] M2 · Add GPUI desktop and headless crates, signed archives and clean-machine install tests on every target, including checksum failure and WSL.
- [ ] M3 · Supply native projects, metadata and credentials. Verify TestFlight and Internal, Closed and production releases, then publish and scan QR links.
- [ ] M4 · Implement the updater and card. Test opt-in, channel switches, tampering, busy crew, interrupted migration, rollback, offline fleet convergence and notification deduplication.
