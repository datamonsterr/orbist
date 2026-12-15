---
name: multidevice-test
description: >
  Run an automated manual-style multi-device test round of Orbist across
  containers and real devices, triage failures, file GitHub sub-issues,
  dispatch fix agents, and rerun failed journeys. Trigger on: "test PR #N
  across devices", "manual multi-device test round", "run multidevice test".
---

# Multi-Device Test Skill (`multidevice-test`)

Run multi-device test rounds + first-time-user exploratory sessions against one
Orbist branch or PR, triage findings with SO subagents, file evidence-backed
GitHub issues, dispatch bounded fix agents, and rerun failed journeys.

## Autopilot (Default Flow)

Contact the human **only** for: (a) missing required items in `scripts/doctor`,
(b) `needs_human` journeys, and (c) `needs_decision` findings.

1. **Doctor (one-time auth/setup check)**:
   ```bash
   .agents/skills/multidevice-test/scripts/doctor [--tier containers|real|both]
   ```
   For real runs, unlock thinkbook before capture. A locked session blocks live J12 and explorer screenshots only.
   If any required item fails, print the checklist fixes once and stop.

2. **Run Scripted Round**:
   ```bash
   .agents/skills/multidevice-test/scripts/run-round --pr <N>
   # or --branch <B> [--tier containers|real|both] [--artifacts ci|local] [--partial] [--only J01,J01b] [--dry-run]
   ```
   `--artifacts` defaults to `ci` (GitHub Actions `release.yml` dry run, skipping the local release cargo build) for `--tier real` and autopilot `verify-fix` reruns, and `local` for containers, both tiers together, desktop-only runs, `--source` and `--scp`. The runner verifies the checkout SHA and polls every 20 seconds for up to 25 minutes for `check` (if present) and Linux x86_64 binaries, adding Linux arm64 when a selected host requires it. It downloads only those per-target artifacts. Round metadata records the run URL, archive digests and required and ignored jobs at download time. Dispatch permission errors trigger a warning and a recorded local fallback. Use `--scp` only with local artifacts.

   For the desktop walk alone, run `scripts/run-round --branch <B> --tier real --only J12`
   on thinkbook. This uses only the isolated thinkbook home, builds the snapshot binary
   in `target/snapshot`, and captures three fixtures plus the installed Hyprland window
   with grim. Only focused Orbist window captures with a matching SHA-256 sidecar
   can be published. Fixtures and phone screenshots stay local. Prefer CLI and never
   send desktop input unless doctor reports a dedicated session. With `--source`, supply both prebuilt binaries in their release directories.

3. **Autopilot Loop**:
   Repeat until `done` or `waiting`. On `waiting`, surface `reasons` and resume after the pending review or decision changes.
   ```bash
   .agents/skills/multidevice-test/scripts/autopilot \
     --round-dir state/rounds/<ts> \
     [--tested-branch <B>] [--split]
   ```
   Execute the returned `actions` respecting `depends_on`:
   - `kind == "run"`: run `cmd` (`scripts/explore`, `scripts/merge-findings`,
     `scripts/report`, `scripts/run-round --rerun-failed`).
   - `kind == "spawn"`: dispatch via SO `spawn_agent` using `prompt`:
     - `triage` / `explorer`: cheap read-only model (run in parallel). By default
       `autopilot` batches all pending fingerprints into **1 `triage`** spawn and
       all pending goals into **1 sequential `explorer`** spawn to save tokens;
       pass `--split` for per-item spawns.
     - `fix` / `journey-repair`: implementer roles, **max 2 concurrent** (harness on auto).
   - In `verify-fix`, run the scoped rerun on each matching open PR, then execute its
     dependent `report --verify-fix` even if journeys failed and the runner exited 1.
     The report publishes evidence and comments on the PR and matching issues.
     Recheck the original round for new commits or merged fixes.
   - For `J12` + explorer screenshots, apply `scripts/ux-review.md`.

4. **Log Learnings**:
   Append one concise dated entry to `.agents/skills/multidevice-test/NOTES.md`.

## Script Reference

| Script | Purpose |
| --- | --- |
| `scripts/doctor` | Read-only auth/setup readiness check (checklist + JSON) |
| `scripts/run-round` | Worktree, build, preflight, host reset/init/install, journeys |
| `scripts/autopilot` | Emit next idempotent `{phase, actions}` JSON for a round |
| `scripts/explore` | Prepare user-only explorer workspace + `run-on`/`screenshot` shims |
| `scripts/merge-findings` | Validate & merge explorer + triage outputs into `round.json` |
| `scripts/report` | Publish evidence, file/dedupe GitHub sub-issues, persist issue map |
| `scripts/hosts/screenshot` | Capture PNG on `thinkbook` or `phone` |
