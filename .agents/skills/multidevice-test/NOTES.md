# Multi-Device Test Learnings Log

Append one dated entry after each completed round. Record host quirks,
flaky infra patterns, stale journey flags surfaced by `scripts/preflight`,
explorer friction themes, and process adjustments. Never record secrets,
tokens, or private user data.

## Entry format

```markdown
### YYYY-MM-DD — Round @ <short-sha> (PR #N | branch)
- **Tier / Coordinator**: containers + real / thinkbook
- **Stock installs (`s1`/`s2`)**: (pass | fail + issue #)
- **Explorer goals**: (connect-three: pass/fail, ...)
- **Stale or drifted commands**: (none | list)
- **Infra / host quirks**: (none | list)
- **Follow-ups for skill**: (none | list)
```

### 2026-12-15 — Rounds 1–7 @ 0c7a169…a740222 (PR #7, datamonsterr/build-everything)
- **Tier / Coordinator**: containers only, rotations c1/c2/c3. Real tier not run yet.
- **Stock installs (`s1`/`s2`)**: fail. install.sh needs Python 3 (#33, needs-decision). Release glibc ≥ 2.39 (#17 → PR #19). Headless artifact links X libs (#18 → PR #20).
- **Scripted journeys**: round 7 J02–J10 pass on all rotations. J01 fails on missing `orbist --version` (#22 → PR #19).
- **Explorer goals**: connect-three pass. run-remote-task blocked (#45), offline-visibility fail (#38), revoke-rejoin fail (#41, #43).
- **Stale or drifted commands**: installer ships one `orbist` binary, with headless via `orbist --headless`. Journeys use `{headless}`.
- **Infra / host quirks**: tailscale serve needs `--operator` plus a localhost proxy, not a path. tophost hostname `dat` is unresolvable, so the sudo warning gets stripped. J03 netfault leaks used to cascade into every later journey; run-round now clears and verifies faults after each journey. Explorers share c1–c3, so they run serialized.
- **Follow-ups for skill**: autopilot `fix` phase with no actions should say what it waits on (PR review / needs-decision). Real tier and phone are still unexercised. Dedupe is now agent-assisted (`duplicate_of`): watch for misses.
