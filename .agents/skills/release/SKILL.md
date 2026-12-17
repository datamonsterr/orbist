---
name: release
description: Run an Orbist release, dispatch a nightly, or promote a tested build to ship stable.
---

Work in orbister/orbist. Follow docs/release.md. Never push or move tags manually.

## One-time setup

- Enable Actions and Pages (GitHub Actions source). Protect main and release tags.
- Create the release environment for main and configure reviewers.
- Set MINISIGN_SECRET_KEY and MINISIGN_PASSWORD and distribute the public key.
- For desktop archives set DESKTOP_SIGNING=true and configure Apple and Windows secrets per docs/release.md.
- Configure ORBIST_RUNNER_LINUX, ORBIST_RUNNER_LINUX_LARGE, ORBIST_RUNNER_LINUX_ARM,
  ORBIST_RUNNER_MACOS_ARM and ORBIST_RUNNER_WINDOWS per docs/development.md.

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
