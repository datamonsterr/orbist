---
name: release
description: Run an Orbist release, dispatch a nightly, or promote a tested build to ship stable.
---

Work in orbister/orbist. Follow docs/release.md. Never push or move tags manually.

## One-time setup

- Run `scripts/release-setup` once (asks nothing; rerunnable). It sets the Blacksmith runner
  variables, creates `nightly` (no approval) and `release` (you approve) environments limited
  to main, and creates the minisign update key. Commit the new `packaging/minisign.pub`.
- Enable Pages with GitHub Actions as the source. Protect `v*` tags with a ruleset.
- Optional: Android upload key secrets for the APK; Apple and Windows signing secrets plus
  `DESKTOP_SIGNING=true` for signed desktop assets (docs/release.md).

## Ship

1. Check the exact main commit and require green CI.
   `gh run list -w ci.yml -b main -e push --commit "$(gh api repos/orbister/orbist/commits/main --jq .sha)" -L 1 --json conclusion,headSha`
2. Dispatch the requested channel once.
   - `gh workflow run nightly.yml --ref main`
   - `gh workflow run promote.yml --ref main -f nightly_tag=v0.1.0-nightly.20261217.1 -f bump=auto`
     Substitute the tested tag or omit nightly_tag for newest. Bump accepts auto, patch, minor or major.
3. Find the matching dispatch with `gh run list -w nightly.yml -e workflow_dispatch -L 5`
   (use promote.yml for stable). Run `gh run watch --exit-status` and select that run.
4. Check `gh release view "$tag" --json url,isPrerelease,assets` for release-entries.json,
   archives, SHA256SUMS, both manifests and configured signatures.
   Check `curl -fsSL "https://orbister.github.io/orbist/updates/$channel/update-manifest.json" | jq .version`.
   Nightly takes the highest eligible version including stable.
5. Report run URL, commit, tag, release URL and feed version, or the skip reason or failing step.
