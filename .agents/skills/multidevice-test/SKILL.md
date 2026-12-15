---
name: multidevice-test
description: >
  Run an automated manual-style multi-device test round of Orbist across
  containers and real devices, triage failures, file GitHub sub-issues,
  dispatch fix agents, and rerun failed journeys. Trigger on: "test PR #N
  across devices", "manual multi-device test round", "run multidevice test".
---

# Multi-Device Test Skill (`multidevice-test`)

Run deterministic multi-device test rounds against one Orbist branch or PR,
triage product and UX findings with agent judgment, file GitHub sub-issues,
dispatch bounded fix agents, and rerun only failed journeys.

## Division of Labor

| Step | Owner | Mechanism |
| --- | --- | --- |
| Preflight, build, reset, init, serve, install, journey execution, budgets, log collection | **Deterministic scripts** | `scripts/run-round`, `scripts/preflight`, `scripts/hosts/*` |
| Failure triage, root-cause reading, fix proposal, spec ambiguity (`needs-decision`) | **Agent judgment** | `scripts/triage-prompt.md` + target source inspection |
| Desktop UI/UX review against GPUI redesign | **Agent judgment** | `scripts/ux-review.md` + `design/gpui-redesign/design.md` |
| GitHub parent/round/bug/ux sub-issues, dedupe, redaction, PR summary comment | **Deterministic scripts** | `scripts/report` |
| Fix agent dispatch (SO, max 2 concurrent, stacked PR onto tested branch) | **Agent judgment** | SO (`spawn_agent`), excluding `needs-decision` |
| Rerun failed journeys & learnings log update | **Script + Agent** | `scripts/run-round --rerun-failed <ROUND_DIR>`, `NOTES.md` |

## The Loop

1. **Preflight & Run** — Execute one command:
   ```bash
   .agents/skills/multidevice-test/scripts/run-round --pr <N>
   # or --branch <B> [--tier containers|real|both] [--partial] [--only J01,J02] [--dry-run]
   ```
   - `run-round` creates a worktree of the target in `state/worktrees/`, builds with `heavy cargo build --release`, and runs `scripts/preflight` (recursively discovering `--help` subcommands and parsing `docs/acceptance.md`).
   - **Hard stop**: aborts unless multi-device cases (`I07, N02, N03, N05, N06, N08, N10, N11, N12`) are implemented, unless `--partial` is passed.
   - **Reset → Init → Install**: calls `scripts/hosts/reset`, `hosts/init`, `hosts/serve-release`, `hosts/install` (or `--scp` for fast reruns). If any `hosts/*` script is absent, marks the step `blocked: tooling`.
   - **Journeys**: runs container tier first (all 3 coordinator rotations, 45 min budget); runs real tier only after containers pass (rotates coordinator 1/round, 90 min budget; batches `needs_human` steps at the end with 30 min wait, reporting unanswered ones `blocked`). Counts distinct journey, step and normalized reason combinations toward the 15-bug cap. Stops rotations with `infra_error` if all journeys hit the same first-step failure.
   - Outputs `state/rounds/<ts>/round.json` and `state/rounds/<ts>/report.md`.

2. **Observe & Triage (Agent Judgment)** — Review `finding_candidates` for an install compatibility issue when GLIBC prevents execution. For every `fail` journey in `round.json`, inspect `state/rounds/<ts>/evidence/` and the target worktree using `scripts/triage-prompt.md`. For `J12` screenshots/snapshots, run `scripts/ux-review.md` against `design/gpui-redesign/design.md`. Append structured findings (`kind`, `case`, `journey_id`, `title`, `what_was_tested`, `repro`, `evidence`, `root_cause`, `proposed_fix`, `verify`, `needs_decision`) to `round.json`.
   Set `"failure_class": "product"` on a confirmed product finding to file it even when the journey is classified as infra.

3. **Report** — File parent issue (`Manual multi-device test`), round sub-issue, deduped bug/ux sub-issues, and one PR summary comment:
   ```bash
   .agents/skills/multidevice-test/scripts/report --round-json state/rounds/<ts>/round.json
   ```
   Use `--dry-run` first to inspect redacted payloads. Never put raw secrets or canaries in issues.

4. **Fix Dispatch (Agent Judgment)** — For clear, actionable `bug` findings (never `needs-decision`), dispatch at most **2 concurrent SO fix agents** (one per bug), each targeting a stacked PR onto the tested PR's branch.

5. **Rerun Failed** — After fix PRs merge into the tested branch, rerun only failed journeys (using `--scp` for fast binary deployment):
   ```bash
   .agents/skills/multidevice-test/scripts/run-round --pr <N> --rerun-failed state/rounds/<ts> --scp <BIN_DIR>
   ```

6. **Update `NOTES.md`** — Append one concise round entry to `.agents/skills/multidevice-test/NOTES.md` recording host quirks, stale journeys flagged by `preflight`, and process improvements.
