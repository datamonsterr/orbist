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
(b) `needs_human` journeys, and (c) `needs-decision` findings.

1. **Doctor (one-time auth/setup check)**:
   ```bash
   .agents/skills/multidevice-test/scripts/doctor
   ```
   Verifies `tophost` (`agent@dat-1`) sudo, `dat-home` sudo, Tailscale operator,
   `TS_AUTHKEY`, `gh auth`, and optional `adb` / screenshot tools. If any required
   item fails, print the checklist fixes once and stop.

2. **Run Scripted Round**:
   ```bash
   .agents/skills/multidevice-test/scripts/run-round --pr <N>
   # or --branch <B> [--tier containers|real|both] [--partial] [--only J01,J01b] [--dry-run]
   ```
   - `hosts/init containers` starts cluster nodes (`c1..c3`) plus pristine stock
     install containers (`s1` = `debian:12-slim`, `s2` = `ubuntu:22.04`, curl +
     ca-certificates only) exercised by `J01b`.
   - Outputs `state/rounds/<ts>/round.json` and `state/rounds/<ts>/evidence/`.

3. **Explorer + Triage in Parallel (SO `spawn_agent`)**:
   - **Explorers** (one per goal, e.g. `connect-three`, `run-remote-task`,
     `offline-visibility`, `revoke-rejoin`):
     1. Prepare each user-only workspace (README + site docs + `--help`, zero source paths):
        ```bash
        .agents/skills/multidevice-test/scripts/explore --goal <GOAL> --round-dir state/rounds/<ts>
        ```
     2. Spawn a read-only/explorer SO subagent (`spawn_agent`, cheap/fast model)
        with the prompt template in `scripts/explorer-prompt.md`. Every host
        command goes through `bin/run-on` (records redacted `transcript.jsonl`)
        and screenshots go through `bin/screenshot` (`hosts/screenshot`).
   - **Triage** (one per unique failed fingerprint in `round.json`):
     Spawn a read-only SO subagent (`spawn_agent`, cheap/fast model) with the
     prompt template in `scripts/triage-prompt.md`, writing to
     `state/rounds/<ts>/triage/<fp>.json`.
   - **UX Review**: For `J12` + explorer screenshots, apply `scripts/ux-review.md`.

4. **Merge & Report**:
   ```bash
   .agents/skills/multidevice-test/scripts/merge-findings \
     --round-json state/rounds/<ts>/round.json \
     --auto-explore \
     --triage state/rounds/<ts>/triage/<fp>.json
   .agents/skills/multidevice-test/scripts/report --round-json state/rounds/<ts>/round.json
   ```
   Use `--dry-run` first when testing. Never put raw secrets or canaries in issues.

5. **Fix Dispatch (SO `spawn_agent`, max 2 concurrent)**:
   For clear `bug` findings with `failure_class == "product"` and
   `needs_decision == false`, spawn at most **2 concurrent** implementer-class
   SO subagents (leave harness on auto) using this prompt template:
   ```text
   Fix GitHub issue #<ISSUE_NUM> on a stacked branch based on `<TESTED_BRANCH>`.
   Read the issue body for repro, evidence, root cause, proposed fix, and verify steps.
   Keep the change minimal, add/update targeted unit tests, run only targeted tests
   for changed files; the controller runs the full gate after merging, and open a PR
   targeting `<TESTED_BRANCH>` with `Fixes #<ISSUE_NUM>`.
   ```

6. **Rerun Failed & Log Learnings**:
   Once fix PRs merge into `<TESTED_BRANCH>`:
   ```bash
   .agents/skills/multidevice-test/scripts/run-round --pr <N> --rerun-failed state/rounds/<ts> --scp <BIN_DIR>
   ```
   Append one concise dated entry to `.agents/skills/multidevice-test/NOTES.md`.

## Script Reference

| Script | Purpose |
| --- | --- |
| `scripts/doctor` | Read-only auth/setup readiness check (checklist + JSON) |
| `scripts/run-round` | Worktree, build, preflight, host reset/init/install, journeys |
| `scripts/explore` | Prepare user-only explorer workspace + `run-on`/`screenshot` shims |
| `scripts/merge-findings` | Validate & merge explorer + triage outputs into `round.json` |
| `scripts/report` | Publish evidence & file/dedupe GitHub round/bug/ux sub-issues |
| `scripts/hosts/screenshot` | Capture PNG on `thinkbook` (grim/gnome-screenshot/import or `--snapshot`) or `phone` |
