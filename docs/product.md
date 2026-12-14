# Orbist product specification

Orbist is a Rust and GPUI desktop app for macOS, Linux and Windows.
Tell one first mate what you want.
It plans and delegates to crewmates, each with its own task and working copy.
Results and decisions arrive as cards.
Add a computer to the same workspace over Tailscale to gain capacity without changing how you submit, steer or review work.

## Scope and evidence

**Inherited** requirements preserve observable behavior from the pinned Infinitary fork, including existing defaults, access boundaries, failure paths, data and phone workflows.
Preserve development-only and platform-limited behavior with its existing availability.
The [generated coverage inventory](infinitary-coverage.md) assigns every indexed page and published wire operation to the acceptance cases below.
For each slice, compare the normal entry point, recorded state transitions, refusals and recovery against the pinned source.
Run the same journeys against Orbist and record the result against its acceptance ID and source rows.
An inventory entry records scope. It never claims implementation or verification.

**New** requirements cover the Rust and GPUI implementation, horizontal scale, and one place to understand cross-machine configuration.
The [GPUI redesign](../design/gpui-redesign/design.md) owns the desktop's visual and interaction design.
Keep the redesign's open decisions open except the move to GPUI, which this spec adopts.
Treat the fork's workflow and repo guidance as reference where the inventory marks it as such.
Orbist's repository rules live in [AGENTS.md](../AGENTS.md).

## Inherited behavior

<a id="i01"></a>
### I01 · Ask, delegate and resume

On a fresh desktop, complete onboarding or run the read-only migration survey, then submit a typed ask and a recorded ask.
Each accepted ask creates a durable task, keeps its project, and remains available after restart.
Demonstrate task dependencies, readiness, tagging, plan changes, parallel isolated crewmates, steering through the durable inbox, report sorting, review handoffs, sequences and scripted programs.
A blocked crewmate keeps its place and resumes on a valid reply.
An interrupted first-mate or crewmate turn restores its conversation or presents an explicit, actionable recovery state.
Preserve teach/learn workflows, task commands, runbooks and task retention/export.

<a id="i02"></a>
### I02 · Cards, stage and keyboard

Reach cards, task board, task detail, browser, file and image viewer, knowledge, project focus, search, Settings and panels from their normal entry points.
Exercise stack/list/conversation views, card threads, evidence, questions, plans, results, risk and merge, attention, ended and past cards, and required actions.
Record exactly which card update a view saw and which decision it made across reconnect.
Check keyboard remapping, focus, scope, recall, global overlay where supported, voices and notices, appearance, language, audio and reduced motion.
Use the design boards for layout and interaction while preserving the fork's actions and states.

<a id="i03"></a>
### I03 · Accounts, routing and usage

Exercise installed harnesses and provider subscriptions, keys and custom endpoints on supported hosts, plus model listing, account restrictions, quota reads/resets, usage and reporting.
Compare task-kind and review routing, cheap decision models, user-selected account/model, budgets, estimates, spent-allowance holds, level and stage decisions, and Active/Preview/Upstream behavior.
A route explains its model and account, skipped options, whether allowance is known, and why it waited.
Test exhausted, unknown and stale allowance data and a disappearing model.

<a id="i04"></a>
### I04 · Projects, delivery and automation

Add and focus each supported project type.
Exercise setup/removal, per-project delivery and autonomy, worktree isolation, change preparation, forge/PR operations, batches, independent reviews, evidence, verification and after-merge actions.
Default delivery asks before merge.
Replay schedule- and event-triggered automation, pause/resume, default-branch project rules and approval of the exact declared rule text, plus outside issue and PR intake.
A retried event or delivery operation preserves its prior durable outcome or reports that it needs reconciliation.

<a id="i05"></a>
### I05 · Tools, knowledge and integrations

Exercise shell and task commands, per-task browsers with human take/return and sign-in rules, file reads and copies, artifacts, web search, image generation, integration actions, personal instructions and skills, saved knowledge/references and user and built-in panels.
Verify tool/panel enablement, skill precedence, browser session isolation, viewer handoff, and a sandboxed agent-authored preview.
Exercise copied-file integrity, interrupted transfer and scoped cleanup of registered leftover processes.
Verify supported hooks and reporting for heavy tasks and macOS background services as documented.

<a id="i06"></a>
### I06 · Permission, consent and privacy

Exercise the action gate on local and remote tools, built-in and externally supplied integrations, local MCP commands, browser sign-ins and secret access.
Verify managed policy strictest-wins, upstream harness limits, pre/post hooks, exact-operation consent and revocation.
Spend one-time approval once and require a fresh decision for changed scope, inputs or destination.
A mismatched MCP command revision cannot create an Always allow grant.
Reject disallowed actions before execution and redact credentials from logs, diagnostics, timelines, parity fixtures and cards.
Verify diagnostics preview and sharing controls, disclosure for audit/usage/feedback destinations, and data sent to phone push and third-party providers against the baseline.

<a id="i07"></a>
### I07 · Devices, phones and recovery

Exercise the window, headless helper, command entry points, remote views and native iOS and Android client journeys at their documented parity levels.
Test LAN, authorized SSH and built-in or system Tailscale paths, pairing, role changes, sign-in on the executing device, removal/rejoin, updates, task move, home move and standby takeover.
A device answers with its pinned identity before its address counts.
During interruption, restore durable progress, with one writer for each store.
Test stale standby, concurrent takeover, old home return, rejected move, unresponsive peer, partial copy and failed update.
Standby takeover requires fresh confirmation and supported device authentication.
If two homes claim the same generation, hold irreversible actions until the user chooses one.
Preserve task state, paired-device trust and the consent required to transfer secrets or approve devices on a new home.

<a id="i08"></a>
### I08 · Saved data and published compatibility

Open copies of representative Firstmate and Infinitary state, including records, settings, credentials, tasks and worktree references.
If a migration is interrupted or reading a newer store is unsafe, keep the original readable and allow a retry or report the recovery path.
Exercise export, retention and reset with explicit scope and confirmation for destructive actions.
Check contract requests, pushes, worker orders, effect/reach boundaries, advertised capability and named-change negotiation, replay, unknown response fields and supported versions against the pinned schemas and rules.
At the baseline, workers require home major 16 while view compatibility includes major 15.
Exercise out-of-window reads and the specific allowed update and plain-message exceptions.
Maintain platform install/update behavior and rejection of untrusted or incompatible packages.

<a id="i09"></a>
### I09 · Diagnostic and evaluation tools

Retain documented diagnostics, opt-in sharing, developer/alpha Observe, freeze recording, provenance capture, corpus export, replay and extraction/evaluation tools under their documented availability and release boundaries.
Compare representative output from scrubbed fixtures and verify normal runs keep development-only controls hidden.
Use developer tooling to verify behavior with reproducible inputs.

## New Orbist behavior

<a id="n01"></a>
### N01 · Native, quiet desktop

Run the desktop in Rust and GPUI.
At rest show the first mate, crew and one composer, with collapsed rails and only the chrome defined in the design.
Open and dismiss the card stack, search, Settings and task detail by keyboard and restore focus on return.
Keep raw transcript, placement/progress details and logs available on demand.
A pending user decision exposes one clear action.
Reduced motion and assistive labels convey all states without relying on motion or color.
Use the design's typography, state cues, sizing and figures.

<a id="n02"></a>
### N02 · Transparent horizontal scale over Tailscale

From one home with active work, explicitly pair two workers on another network over the tailnet.
Submit a batch through the same composer and observe concurrent work on eligible workers, bounded by each machine's declared capacity.
Keep one durable identity for each task and execution attempt.
On reconnect reconcile assignments and recover output by that identity.
If a worker drops after assignment, show its last known state, continue independent work, and reroute only work that never started or is safe to resume on another machine.
If a side effect's result is unknown, hold that step for reconciliation instead of replaying it.
Show why availability, locality, capabilities, quota, policy or capacity prevented placement, and allow explicit placement.
Verify both system and built-in Tailscale with the existing pairing trust model, including a correct address presenting the wrong identity and a device on another tailnet.

<a id="n03"></a>
### N03 · Effective configuration per computer

From one Devices or project surface, inspect and change eligible machine defaults and per-project settings for harness/account references, tools, skills, MCP servers, permission rules and routing constraints.
Show each effective setting, its source, where it executes and whether the worker has applied its revision.
Managed and local harness limits still apply.
Apply task/project/device preferences only within those limits.
Test an offline edit and two competing edits: the worker reports its last applied revision, stale edits have a clear conflict outcome, reconnect converges, and work needing the pending revision waits.
Credentials remain with the authorized device or secret custodian.
A remote peer receives only the authority needed for the approved operation.
Before an operation that sends data or changes a trust boundary, show the target machine or service, exact operation and affected data, requested scope and consequence.
Unavailability, denial, timeout, policy change or stale approval must leave the operation unexecuted and preserve queued work for recovery.

<a id="r01"></a>
### R01 · Delivery and reuse

Use the smallest implementation that passes comparable journeys.
Orbist is the sole routing owner and retains task identity, placement, consent and recovery.
Use SO's eligibility and ranking patterns as a reference.
Use SO for discovery or execution if its adapter honors Orbist's selected machine, account and model or returns a refusal before launch.
Verify that an unavailable selection yields a refusal and that no other selection launches under the original approval.
Reuse Sorcar's GPUI components, diff and terminal/worktree pieces where compatible.
Use stablyai/orca as a reference for worktree and session behavior missing from those pieces.
Use rust-anything selectively to record deterministic legacy TypeScript behavior and compare it to Rust, with scrubbed inputs and pinned fixtures.
Check applicable licenses before adopting code and keep provenance for reused dependencies.
Port behavior in slices through normal entry points and keep the desktop, home and worker on the same behavior contracts.

<a id="r02"></a>
### R02 · Repository checks

Use the [repository instructions](../AGENTS.md) and the single `scripts/check` gate.
Run isolated scenario tests where they close a parity or recovery gap.
Regenerate and verify the inventory with the command in its header when changing the baseline.
Keep release, CI and evidence boundaries covered where they protect shipped behavior.
Infinitary's delivery rituals and toolchain commands are reference for the parity audit. Orbist's repo rules are defined here and in AGENTS.md.
