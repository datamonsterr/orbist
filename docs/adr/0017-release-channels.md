# ADR 0017 · Stable and nightly release channels

Proposed 2026-12-17. Extends [N08](../product.md#n08) and [the release plan](../release.md).

## Context

Releases needed a hand-written pin, a hand-pushed tag and GitHub-hosted runners. Only `stable` and `alpha` channels existed, the desktop never checked for updates, and the public URLs still named the old `datamonsterr` owner.

## Decision

- **Channels.** `stable` and `nightly`. `nightly` replaces `alpha`; saved data and manifests that say `alpha` read as `nightly`. A nightly install takes the highest eligible version from either channel, so a promoted stable release always supersedes the nightlies it came from.
- **Versions.** Stable is `vX.Y.Z`. Nightly is `vX.Y.Z-nightly.YYYYMMDD.N`, where `X.Y.Z` is the next stable version (the latest stable tag with the patch bumped, or `0.1.0` before any stable) and `N` is the run attempt for that day. SemVer orders every nightly below its stable. CI stamps the version into the crate manifests at build time and never commits it.
- **Nightly.** A scheduled workflow runs daily at 02:00 UTC and on manual dispatch. It skips when `main` has not changed since the last nightly tag, requires green CI on that commit, tags it, builds, signs and publishes a GitHub prerelease.
- **Promotion.** The `Promote to stable` workflow takes a nightly tag (default: the newest), an optional `bump` (`patch`, `minor` or `major`, default the nightly's own `X.Y.Z`), tags the same commit `vX.Y.Z`, rebuilds with the stable version and publishes a full release marked latest. Nothing is merged between branches: stable and nightly are tags on `main`, and promotion picks a nightly that has been in use.
- **Pins.** The release workflow writes the entry list for each tag as the release asset `release-entries.json`. A committed `release-notes/releases/<tag>.json` still wins when present. A stable pin covers every unpinned entry since the previous stable.
- **Feeds.** Pages publishes one signed feed per channel at `<site>/updates/<channel>/update-manifest.json` with `.minisig` and the `.txt` form. Each release run redeploys Pages, which also rebuilds the changelog and What's New from release assets. Installers, the desktop and headless nodes read these feeds.
- **Clients.** The desktop and headless nodes check the feed at start and every six hours. By default they notify only. Installing needs the user's consent, or the automatic-updates setting, and a valid minisign signature from the key built into the binary (`packaging/minisign.pub`). Without that key, clients only notify and link to the release page. Package-managed installs (`.deb`) notify and point to the package.
- **Runners.** Linux jobs run on Blacksmith (`blacksmith-4vcpu-ubuntu-2404`, `-arm`), macOS arm64 on `blacksmith-6vcpu-macos-27`, and Windows x86_64 on `blacksmith-4vcpu-windows-2025`, each through a repository variable with a GitHub-hosted fallback. macOS x86_64 and Windows arm64 stay on GitHub-hosted runners because Blacksmith has no such runners.
- **Operator.** The `release` skill dispatches nightly or promotion and reports the run. People trigger releases; they never tag by hand.

## Consequences

Alpha tags remain readable but are no longer produced. A stable release costs one dispatch. Feeds depend on Pages, so a failed Pages deploy delays update notices but never breaks installation from release assets.
