# Orbist product specification

Orbist's target is a Rust and GPUI desktop app for solo product builders on macOS, Linux and Windows.
Native SwiftUI for iPhone and iPad (iOS 18+) and Kotlin/Compose for Android 10+ provide remote views of the active Rust coordinator. Phones never execute agent work or serve as coordinators, workers or voters.

Planning recommendation only, with no committed schedule. Establish the Linux/macOS core first, then integrate both phone clients, then address Windows as a separate desktop target.

Start with a fresh workspace. Ask the global first mate or a project's first mate to plan and delegate to crewmates with their own tasks and working copies.
Review results and decisions as cards. Add trusted computers over a direct connection or encrypted relay for more capacity and continued work when the laptop closes.

When goals compete, prioritize execution quality, minimal interruption, a simple interface, subscription use, resource efficiency, then speed. Consent and configured limits always constrain the available choices.

## Scope and evidence

**Inherited** cases require [Infinitary](https://github.com/infinitary-labs/infinitary-apps) UX parity except for the explicit Orbist changes below. Preserve existing defaults, access boundaries, failure paths, supported saved data and phone workflows elsewhere.
Preserve development-only and platform-limited behavior with its existing availability.
For each slice, compare the normal entry point, recorded state transitions, refusals and recovery with Infinitary.
Record Orbist journey results under the corresponding case ID in the [acceptance map](acceptance.md).

**New** cases cover the desktop, first mates, project context, and fleet operation and recovery.
The [GPUI redesign](../design/gpui-redesign/design.md) owns the desktop's visual and interaction design.
The current interaction rules in that guide supersede conflicting examples in the archived boards. Open visual decisions remain open.
Orbist's repository rules live in [AGENTS.md](../AGENTS.md).

## Inherited behavior

<a id="i01"></a>
### I01 · Ask, delegate and resume

Publish pending writes only after saving them. On failure, preserve the composer and the last saved queue, including retry keys.

User intake defaults to the title and shows “No automated check”. The [MCP task_create and crew_launch tools](../crates/headless/tests/mcp.rs) require a nonempty `criteria` string or an explicit “No automated check” waiver, including backlog creation and plan open, revise and run. Carry criteria verbatim into prompts and checkpoints. Wait for a notice on busy or Held work without retrying or raising limits. Verification requires a criterion and a passing last check or explicit waiver. [Delegation tests](../crates/engine/src/work/intake.rs).

Ask Global how a project is going. Its output card counts done, in-progress and blocked work, lists recent pull requests found in evidence and shows pending decisions.

Grant commands a timeout in seconds and resident memory ceiling in bytes (defaults 30 minutes and 8 GiB). Clamp larger agent requests and show the clamp on the card. Monitor command descendants, stop only the launched process group at timeout or excess RSS, and report the observed memory peak. Journal one failure, replay it without execution and count distinct failures toward the repeated-command stop.

Board → Backlog shows explicitly held queued tasks until released ([#197](https://github.com/orbister/orbist/pull/197)). Done · 7d counts landed tasks whose last recorded run ended less than seven days ago. Exclude missing and future times. Older tasks remain in history.

In desktop Settings → General → Dictation, enter an OpenAI-compatible base URL, model and optional API key. Verify checks the transcription route and saves them together in this computer’s vault. Allow HTTPS and loopback HTTP. Record to cloud then Stop appends text to the editable composer without sending. Report rejected keys, unavailable endpoints and missing microphones without exposing credentials in logs, traces, errors, cards or sync.

On a fresh desktop, complete onboarding without importing legacy state, then submit a typed ask and a recorded ask. Verify onboarding neither reads a legacy installation nor requires a Git repository.
Desktop Talk uses the default microphone through FFmpeg and transcribes locally through whisper.cpp. Install `ffmpeg`, `ffplay` and `whisper-cli` on PATH. Use PulseAudio on Linux, AVFoundation on macOS or set `ORBIST_MICROPHONE` to the DirectShow input name on Windows. In Settings → Appearance download the multilingual Whisper Tiny model (78 MB). This keeps audio local and requires no provider key. Phones use keyboard dictation. Select Talk or Alt+M to start, Accept or Alt+M to transcribe, or Abandon or Alt+B to discard. Review and edit the transcript before pressing Enter. [Denied access, silence and failure](../crates/desktop/tests/live.rs) leave the composer editable.
Each accepted ask creates a durable task, keeps its project, and remains available after restart.
In the [local MCP review journey](../crates/headless/tests/mcp.rs), a reviewer opens one review per task with `report_publish`, a brief in `body` and comma-separated same-mate task IDs in `review_order`. Each contributor publishes its own `body` and optional `evidence` with `reviewer` and `revision`. Hold dependent reports until their prerequisites arrive. The reviewer reads ordered reports as untrusted data in `task_status` and submits evidence with its own ID and revision when ready. Show the handoff in the task record.
In the [live task board and MCP plan journeys](../crates/desktop/tests/live_run.rs) and [MCP plan tests](../crates/headless/tests/mcp.rs), `crew_launch` opens, revises and runs dependency plans while `task_create` can hold backlog work. Blocked tasks stay held until every prerequisite finishes, release once when ready, show their real engine plan steps, tags, dependencies and isolated working-copy paths in the task board and record, and keep parallel crewmates editing the same relative path in distinct copies.
Demonstrate task dependencies, readiness, tagging, plan changes, parallel isolated crewmates, steering through the durable inbox, report sorting and review handoffs.
From the desktop task record, [steer the active attempt](../crates/desktop/tests/live.rs). Show Queued until the durable task inbox confirms delivery. Replay across interruption without duplicates and [reject changed targets and revoked senders](../crates/headless/src/service/steering.rs).
A blocked crewmate keeps its place and resumes on a valid reply.
When a task waits on an approval or question, show a "Needs you" badge on its canvas node, a waiting decision count on the composer that opens the card, and a count on the Cards button. Opening the waiting task's detail sheet embeds the decision inline with a plain-language summary, risk class (`read-only`, `writes`, `network`, `secrets`), collapsible raw command, and matching actions and keyboard hotkeys; hide empty detail fields rather than rendering blanks.
On completion or a question, pop up the result card automatically over the canvas (non-modal, dismissable) and fire a system notification through the notify setting; clicking the notification focuses Orbist on that card. Output cards can be pinned to the canvas as persistent notes (summary, links, changed files, PR) that survive restart and sync to the phone; finished crew nodes leave the canvas once their output card is shown while history remains in the board and cards list.
An interrupted first-mate or crewmate turn restores its conversation or presents an explicit, actionable recovery state.
Preserve teach/learn workflows, task commands, runbooks and task retention/export.

<a id="i02"></a>
### I02 · Cards, stage and keyboard

Use the durable completion time for [review age](../crates/headless/src/view.rs). Show oldest pending outcomes first on desktop and mobile. Remind once per result after four hours (ORBIST_REVIEW_REMINDER_SECONDS). Never auto-accept or merge. Repeat Stop against the same checkpoint to confirm after seeing the affected work.

Reach cards, task board, task detail, browser, file and image viewer, knowledge, project focus, search, Settings and panels from their normal entry points.
Exercise stack/list/conversation views, card threads, evidence, questions, plans, results, risk and merge, attention, ended and past cards, and required actions.
Record exactly which card update a view saw and which decision it made across reconnect. Order visible pending decisions by urgency, then oldest first with ID as the tie-breaker. Approvals, consent holds and account attention are urgent. Questions and merge reviews follow. Evidence, outcomes and installed-release notes are informational. Acknowledging a hold or merge review records the update seen without granting consent, releasing the hold or merging. Wrap keyboard navigation and advance focus after resolution.
Persist desktop shortcut overrides and removals across restart. Reset restores the platform default. Reject collisions without running the existing command. Show whether a shortcut works while typing. Reserve plain text, editing keys and Enter for focused inputs. Up and Down browse the current first mate’s sent messages and restore the unsent draft. In search they move through results.
Global card overlays are unsupported on macOS, Linux and Windows. Explain this in Keyboard settings. Register no system hotkeys and leave other apps’ focus untouched.
Check voices and notices, appearance, language, audio and reduced motion. In Appearance, click Change or focus it with Tab and press Enter to cycle through English, Español, Tiếng Việt, 简体中文, 繁體中文, 日本語, 한국어, Français, Deutsch, Português (Brasil), Русский and العربية. The interface changes immediately and remembers the language after restart. Missing translations use English. [New card notices](../crates/desktop/tests/live.rs) play a local FFplay chime at the selected volume when Notice sound is on. Mute silences notices and ambient music. Missing audio devices leave visual alerts available. [Model downloads](../crates/desktop/src/audio/mod.rs) show progress, verify SHA-256 before installation and offer retry from the beginning after interruption.
Use the design boards for layout and interaction while preserving inherited actions and states.

<a id="i03"></a>
### I03 · Accounts, routing and usage

For another computer, choose “Sign in on <device>” in Intelligence. The worker starts native Codex device authorization. Complete the prompt in the worker’s terminal. If no terminal is available, sign-in fails without writing the code to service logs. Only progress travels back. Keep credentials, codes and login files on the target. Offer the CLI's sign-in link whatever its query looks like (including one opaque token), provided it is https on a vendor host without userinfo, fragment or control characters, on a sign-in path and without an issued secret such as `access_token`, `id_token`, `client_secret` or an authorization `code` (`code=true` is a request flag). When the CLI asks for a code or no acceptable link arrives, show why with the recovery command instead of waiting silently, and never record the refused link.

In Intelligence → Accounts, Claude, Codex and Antigravity start the provider CLI on the host. Codex uses device authorization. Orbist alone opens the verification link on request. A linked desktop watches its own session for a URL, optional user code and completion, and can cancel. Never relay a pasted authorization code, CLI output or tokens. Attach directly to a running local coordinator when its identity matches the saved link. On the host, Antigravity uses `agy login --no-browser` and Pi accepts vault keys for OpenRouter, Grok and Kimi Code. Grok remains a Pi provider. Keep key entry, authorization-code submission and endpoint review local per [ADR 0013](adr/0013-credential-custody.md).

Each account menu edits its public label, model, token price, total spending budget and Use on project IDs. Check scope again before spawn. Bind first mate and crewmate independently by project. Share with named workspaces explicitly. Admit runs once per workspace and run ID against one provider allowance. **I03.8** Reserve for interactive removes the account from automatic crew selection. Concurrency cap limits simultaneous launches. Cooldown holds new launches until cleared. Show saved values on the row.

Run Claude and Codex cloud work only through the user’s signed-in CLI. Keep subscription tokens out of storage and relay. Codex 0.173 lacks exec --cloud, 0.177.4 uses --env. Claude 2.1.337 reserves --environment for self-hosted pools, so configure the hosted environment in Claude before launching. Follow [one-task provisioning, bootstrap and rotation](provider-cloud.md). Scoped MCP and hooks connect outbound. Gated PreToolUse fails closed on relay failure.

Ask Global for usage by project. Group recorded tokens, runs and seconds by device and AI account. Prefer task quota charges over recorded turn tokens and label missing measurements.

Usage → Work scopes totals, daily bars, models, recent charges and savings to Global or one project. All includes unattributed charges. Wrapped shows the leading work share and total tokens in that period and scope, or an empty state, without sending a prompt.

In Intelligence, add Grok through the Pi key flow ([#233](https://github.com/orbister/orbist/pull/233)). The local account menu sets or clears Reserve for interactive, a positive concurrency cap (including one) and manual cooldown independently. Apply [N07](#n07) on subsequent assignments. Keep existing runs and other account settings intact.

In Intelligence, Custom API checks an HTTPS or loopback base URL with GET `/models`. Enter a key to save after success or leave it blank to reuse the credential for that exact base. No First Mate is needed. See the [live restart journey](../crates/desktop/tests/live.rs).

Keep Infinitary UX parity except for Orbist's native drivers and account switching under [N03](#n03), smart distribution under [N07](#n07) and runtime ownership under [R01](#r01).
Orbist lifts Infinitary's role restriction. Select Antigravity (`agy acp`) as the global first mate, any project's first mate or a crewmate.
Exercise installed harnesses, subscriptions, keys and custom endpoints on supported hosts. Verify model lists, `Use on` account restrictions, quota reads and resets, usage and reporting.
Compare task-kind and review routing, cheap decision models, user-selected account/model, budgets, estimates, spent-allowance holds, level and stage decisions, and Active/Preview/Upstream behavior.
[Live route settings](../crates/desktop/tests/live.rs) persist in the engine. For [ordinary Claude and Codex launches](../crates/desktop/tests/live_run.rs), Active uses a matching available account model or the mate slot. Preview compares without advancing rotation or saving a decision. Upstream keeps the baseline. Each Active, Preview or Upstream route explains its model and account, skipped options, whether allowance is known, and why it waited.
Verify [workspace sign-in](#n10) grants no harness or integration access. Share one provider account explicitly across two workspaces and verify both consume the same allowance under [N07](#n07).
Test exhausted, unknown and stale allowance data and a disappearing model. Cache successful CLI version probes by executable identity. Retry failed probes. Count repeated usage snapshots once, distinguish cache reads and writes and keep estimates separate from reported charges. Unknown usage stays unknown.
In [live Intelligence and Usage](../crates/desktop/tests/live.rs), show sign-in method, masked key label, CLI version, current holder and eligible computers. Compare usage with the elapsed share of a known window. Show the last successful read and retain it as stale when refresh fails. Only confirmed exhaustion triggers a shortage. Show reset time or unknown and offer waiting or switching accounts as appropriate.

<a id="i04"></a>
### I04 · Projects, delivery and automation

Rigor controls merge review. The strict level requires manual merge. Cost limit can hold new work at the configured cap. Task key sets a local card prefix of 1–16 ASCII letters or digits. Keep durable task IDs unchanged. New projects go in selects an existing folder for relative project paths. Reset restores the home folder. Absolute paths still work.

Migrate a Firstmate setup registers each selected project folder in place with a new goal. Leave legacy history, settings and credentials untouched. Move repository changes project membership while preserving the checkout and pending Git targets ([#203](https://github.com/orbister/orbist/pull/203)).

Add and focus each supported project type.
Show [independent reviewer evidence](../crates/headless/tests/mcp.rs) with the reviewer and revision on a merge card. Acknowledging it grants no merge authority.
Exercise setup/removal, per-project delivery and autonomy, worktree isolation, change preparation, forge/PR operations, batches, independent reviews, evidence, verification and after-merge actions.
Default to autonomous execution within project and task grants. Where authorized, check, independently review when required, merge and deploy without another prompt. A task-specific request to review before merge overrides a standing grant. Withhold deployment permission and verify the release waits even after a successful merge.

[Live desktop delivery](../crates/desktop/tests/live_run/delivery.rs) starts from a clean, committed task worktree. The Merge card shows the commit author and revision. Select Pull request to publish the detached commit on a task branch, Local merge for a clean fast-forward on this computer, or Batched pull request to group PRs by project. Pause and resume the batch in project settings. A failed check holds only its member. Check the local head and the PR again at merge and supply the verified SHA to GitHub. If an interruption leaves an external write uncertain, hold it for reconciliation without replaying it.

Use GitHub device sign-in or explicitly choose an existing host login. For a key, provision the host with `gh auth login --with-token` before choosing that login. Orbist never accepts a token in a desktop request. Cancelling sign-in gives no authority to use cached credentials.

Set standing grants separately for opening a PR, checking, reviewing, merging and deploying. **Ask first** requires a decision at each step. **Follow app** defaults to autonomous delivery within grants, as does **Run on its own**. A missing grant leaves a one-step action on the card. **Quick** requires Git diff checks and passing reported PR checks where applicable. **Default** adds independent review of the patch by another account. **Careful** also requires explicit merge approval. Request “review before merge” in the task or on its card to require both review and an explicit merge decision.

**Own amount** sets an editable project cap in priced ledger units. At or above that cap, hold new runs and paid review. With no amount entered, hold until one is set. **Follow app** inherits the existing account allowance. **No limit** removes the project cap. Account availability still applies.

After merge, keep the release waiting across restart until deployment is authorized. Opt in with a GitHub `workflow_dispatch` workflow at `.github/workflows/orbist-deploy.yml`. Dispatch it on a new tag pinned to the merged revision. Without a configured workflow the local merge stays held for deployment. The receipt confirms dispatch only.

Create a draft in Settings → Automation. Save changes and approve the exact displayed sentence. Project rules require that same UTF-8 text, with no added newline, in `.orbist/rules/<id>.txt` on both the local default branch (origin/HEAD branch name, falling back to main) and the working copy. Any edit clears approval. The home checks daily and weekly schedules in the chosen time zone, skips paused occurrences and shows next run, history and notes. A line starting with `Requires:` lists comma-separated actions. Admit all together against the pinned worker’s advertised capabilities or the home’s built-in ask action. Recheck before placement.

Replay schedule- and event-triggered automation, pause/resume, default-branch project rules and approval of the exact declared rule text, plus outside issue and PR intake. Settle each source, project and event ID once, even when the sender retries before the first delivery finishes. Return the original outcome on replay, including refusals when a rule was off. An interrupted delivery remains retryable after restart.
Deduplicate issue and PR events by authenticated source, project and event ID across restarts. A retried event or delivery operation preserves its prior durable outcome or reports that it needs reconciliation.

<a id="i05"></a>
### I05 · Tools, knowledge and integrations

Knowledge graph connects the selected purpose to its live tasks. Draw only membership edges, including an empty center when no tasks exist. See [knowledge and repository work](https://github.com/orbister/orbist/pull/203).

Maintain a single skill bank. Harness adapters expose eligible skills, MCP definitions and hooks to each account. Integrate OtherSkill into System 1. One toggle enables routing after any required credential setup. Disabling it or losing the router restores native discovery automatically. First Mate always has the built-in `orbist-config` skill, including during offline recovery.

[Settings and agent launches](../crates/desktop/tests/live.rs) use the same skill selection for the current project and account. Project skills win over personal skills, then plugins. The embedded recovery skill stays available offline. Runbooks can be switched on or copied. Without an agent account, Settings disables handoffs for devices, project folders, repositories and secret import. Search setup works directly.

[Heavy tasks](../crates/headless/tests/settings_api.rs) require an exact allowlisted command before pre- and post-hooks run. Automation reports host load, hook failures and supported macOS service actions. Restart permission stays unknown until macOS confirms or denies it. Each attempt requires confirmation, including retries after denial. Check process targets one registered scope and PID and verifies its command and start identity.

[Connect an MCP integration](../crates/headless/src/integrations.rs) on the coordinator with an absolute executable path or an HTTPS endpoint. Plain HTTP is available for loopback development. Use a wrapper executable for arguments or credentials. Check now and scheduled checks use tool discovery. The account label comes from the server’s tools/list result under `_meta.account` when available. Ask requires confirmation for the displayed arguments. Always applies to one action until changed or disabled. Settings counts signed-in and configured integrations and confirms removal of one saved configuration and its health record. Google content and Inbox notes remain design fixtures.

Exercise shell and task commands, per-task browsers with human take/return and sign-in rules, file reads and copies, artifacts, web search, image generation, integration actions, personal instructions and skills, saved knowledge/references and user and built-in panels.
On Unix, open Browser from a task record, enter an HTTP(S) URL, grant its origin and open it in local Chromium. Take control, select a page field, type and return control. Revocation closes the active profile. Grants and control survive restart. Temporary page sessions and credentials stay local. See the [CDP journey](../crates/headless/src/service/browser/tests.rs) and [remote refusal](../crates/headless/src/remote.rs).

Verify tool/panel enablement, skill precedence, browser session isolation, viewer handoff, and a sandboxed agent-authored preview.
Connect GitHub from the Integrations board without an agent. Orbist runs the `gh` device sign-in in a private configuration folder on the host computer, records the forge identity and disconnects through the same record. It uses an existing host `gh` login only when the user chooses it. Forges without a device sign-in stay disabled with a reason.
Verify an MCP row distinguishes a program on the coordinator from an addressed server. Reveal the command on demand and omit unknown locations for earlier peers.
Exercise copied-file integrity, interrupted transfer and scoped cleanup of registered leftover processes. For progressive MCP discovery, list authorized matches within a byte budget and fetch a bounded schema on demand.
Verify supported hooks and reporting for heavy tasks and macOS background services as documented.

<a id="i06"></a>
### I06 · Permission, consent and privacy

Signed-in sites groups active provider logins and verified API bases. Reads in 14 days counts credential disclosures by day including today. Move from another tool lets the user copy one named secret at a time into the masked keyring form. Never send the value to chat or delete the source. Preserve history on export failure or cancelled deletion.

Settings → Secrets shows the local service keyring status, active provider logins and verified API bases. Check again probes the keyring. Read history lists each stored credential disclosure by name, time and scope, including clipboard, granted child and API reads. Confirm export to write only those fields or confirm deletion to clear history. See the [live vault journey](../crates/desktop/tests/live.rs).

Treat discovery, import, deployment, code execution, publishing and privilege escalation as separate grants. Validate repository identity, revision, paths, hashes and executable content before use. Reject escaping links, unexpected commands, embedded credentials and credentials disguised as configuration. Recheck grants at execution. Never inherit credentials through shared assets or grant a repository authority to raise its own privileges.

Exercise the action gate on local and remote tools, built-in and externally supplied integrations, local MCP commands, browser sign-ins and secret access.
Launch every harness in its autonomous mode by default (Claude Code `--permission-mode bypassPermissions`, Codex `approval_policy="never"` with `sandbox_mode="danger-full-access"`, and Antigravity/ACP `--dangerously-skip-permissions`) so driver tool prompts do not interrupt normal work and Orbist's own effect gate (publish, deploy, protected pushes, secrets, spend) is the sole source of approval cards. Provide a per-project "Ask before tools" override that restores driver permission prompts. Permit "Always for this project" on approval cards only where I06 allows it (excluding secrets and network risk classes).
Verify managed policy strictest-wins, upstream harness limits, pre/post hooks, exact-operation consent and revocation.
Spend one-time approval once and require a fresh decision for changed scope, inputs or destination.
At coordinator startup, read optional `managed-policy.json` from the data directory. Map exact action names to `Allow`, `Ask` or `Deny`, for example `{"agent/Bash":"Ask","mcp.launch":"Deny"}`. Managed limits cannot expand local authority. Invalid policy blocks startup. Settings → General shows the source and count when rules apply. Local approval cards offer Allow once and Deny, plus Always for this project on eligible requests. Always covers the reviewed operation within its task and attempt. Review and revoke grants in General. Revoked grants show Ended. Older peers fall back to Once. See the [desktop journey](../crates/desktop/tests/live_run.rs).
A mismatched MCP command revision cannot create an Always allow grant.
Reject disallowed actions before execution and redact credentials from logs, diagnostics, timelines, parity fixtures and cards.
Inspect [vault injection](#n03), [sync exclusions](#n10) and [inventory commits](#n11) with a planted secret. Verify it reaches only the authorized subprocess.
Recheck the approving device’s enrollment before sending queued diagnostics, including after restart. Usage reporting records scrubbed desktop and enrolled phone reports in `diagnostics.jsonl` on this computer only after preview and approval. Hold queued reports when consent is off, the pairing grant no longer matches or the log is unavailable. Verify diagnostics preview and sharing controls, disclosure for audit/usage/feedback destinations, and data sent to phone push and third-party providers against the baseline.

<a id="i07"></a>
### I07 · Devices, phones and recovery

Accept up to 20,000 UTF-16 units in phone asks, including offline replay. Both pickers recompress JPEGs to fit 4 MiB each or identify the failed item and keep the remaining draft.

Connections from other devices shows approved desktop fingerprints and roles even when disconnected. End removes the selected grant and pending request locally, including while the listener is off. Reconnection requires fresh authorization. Phone Take over follows the [coordinator transfer journey](https://github.com/orbister/orbist/pull/207) and [N05](#n05).

In Settings → Devices, show each computer’s address, accounts, role and update progress. Report remote update and restart outcomes. Allow renaming a computer and editing its recorded address without changing its pinned identity. List approved desktop connections and end access by revoking the corresponding desktop key.
Exercise the window, headless helper, command entry points, remote views and native iOS and Android client journeys at their documented parity levels.
On each phone start with the local sample and verify that actions stay isolated from real work. In the installed app, scan a single-use pairing QR code once and confirm the computer. Keep [store links](#n08) separate from pairing.
Use the [Unix companion](mobile.md#pair-with-a-computer) to exchange text with a human operator, answer questions, annotate notes and revoke a phone. Keep the composer, cards and annotations usable on narrow screens and in landscape. Offer generic new-card alerts only by opt-in while connected. Verify background push separately.
The companion shares one conversation and board. The [coordinator phone host](adr/0007-phone-wire-and-trust.md) accepts the same native invitation and WebSocket protocol. Validate photo batches before saving any files and isolate replay keys by phone and pairing grant. With a production coordinator, switch between Global and two projects, send an ask, inspect tasks and cards and answer a decision in the intended conversation. Preserve selection and drafts across reconnect. A project filter alone cannot establish separate conversations.
Mobile v1 advertises Automation list and Pause all, integration list and status checks. Knowledge remains unavailable on phones. Bind each request to the paired identities and current grants. Reject changed identities, expired approvals and revoked clients, including queued writes on reconnect. Show unsupported actions as unavailable with a reason and never send an unsupported request. After failover verify the new authority, reconcile pending replies and resume the same task without repeating an approval or effect. See [mobile verification and gaps](mobile.md#verification).
Open [Conversation](mobile-plan.md) before the first send. Search loaded rounds, read earlier pages and open a waiting card on Home. Keep each computer and project's drafts and photos separate. All projects reads across projects and addresses new asks to Global. Returning from another project must restore the original draft. Check task status before offering a change. Recording a decision on a phone never grants execution permission.

Exercise [offline queues and device approval](#n10) on both mobile platforms. Only an explicit Queue action may submit an offline draft. Preserve attached photos when queueing text. After a lost reply, keep the same request key and destination on retry. Explain terminal refusals and let the user recover the text. Removing a local record cannot cancel work the computer already accepted.
Test direct and relayed connections under [N02](#n02), authorized SSH and built-in or system Tailscale paths, pairing, role changes, delegated access and remote sign-in, removal/rejoin, updates, task move, home move and standby takeover.
A device answers with its pinned identity before its address counts. For headless LAN and SSH enrollment, bind the offer to the member’s public key fingerprint and verify the home fingerprint on connection. SSH also requires the pinned host key. A coordinator that refuses an unpinned device sends a reason first, so the worker reports that it was not pinned or trusted and points at `--pin` and `remote-key`. The coordinator log names the address and the start of the key. `remote --state DIR` without a saved home link names the missing `remote.json` and the `remote-join` command.
Clicking a computer or phone row opens its detail page by mouse or Enter; the ⋯ menu stays separate. A computer's page is Health and history. A phone's page shows its status, last contact, whether it may approve and revoke devices, and Remove. Your first mates lists Global and each project's first mate with the computer it runs on, and offers Take over only when a standby handoff is available; with none it says so and offers Add a project. Add a phone opens a dialog with a one-use link and QR with the time it has left, Copy link, New code and Revoke, closed by Close or Escape with focus returned to the page. A phone that found the computer nearby or was given its address still joins only with the link.
When the home computer is unreachable, a paired phone with permission can review standby readiness on `/phone` and confirm a fenced standby takeover with biometrics and an idempotent replay key, never promoting on timeout alone.
Reopen a view mid-move and recover all six steps, including the receiving machine’s progress. With an older peer, fall back to stage and text without requesting unsupported progress fields.
During interruption, restore durable progress, with one writer for each store.
Test stale standby, concurrent takeover, old home return, rejected move, unresponsive peer, partial copy and failed update.
Exercise authenticated, confirmed manual standby takeover. Apply automatic failover only under [N05](#n05).
If two homes claim the same generation, hold irreversible actions until [N05](#n05) establishes one authority or the user chooses one and the other is fenced.
Preserve task state, paired-device trust and the consent required to transfer secrets or approve devices on a new home.

<a id="i08"></a>
### I08 · Saved data and published compatibility

Start fresh. Legacy Firstmate and Infinitary data import is outside scope. Exercise upgrades of Orbist's own records, settings, credential references, tasks and worktree references.
If an Orbist migration is interrupted or reading a newer store is unsafe, preserve the original, show a recovery screen with Retry and Recover, and hold local and remote starts until recovery finishes.
Exercise export, retention and reset with explicit scope and confirmation for destructive actions.
Check contract requests, pushes, worker orders, effect/reach boundaries, advertised capability and named-change negotiation, replay, unknown response fields and supported versions against the supported schemas and rules.
At the baseline, workers require home major 16 while view compatibility includes major 15; version-skew messages name both versions and which side to update.
[Live cards](../crates/desktop/tests/live.rs) use an [additive wire extension](../crates/protocol/tests/i08_compatibility.rs) without a major bump. Keep the original question, approval and outcome shapes. Send merge, evidence, attention, consent and whats_new as an outcome with optional `card_kind`, readable `lead` and the observed `update`. Baseline decoders see an outcome. Show unknown kinds as generic notes with no actions.
Exercise out-of-window reads and the specific allowed update and plain-message exceptions.
When upgraded data cannot be opened or restored, hold local and remote starts until manual recovery. Maintain platform install/update behavior and rejection of untrusted or incompatible packages.

<a id="i09"></a>
### I09 · Diagnostic and evaluation tools

Retain documented diagnostics, opt-in sharing, developer/alpha Observe, freeze recording, provenance capture, corpus export, replay and extraction/evaluation tools under their documented availability and release boundaries. An alpha build is a nightly/prerelease build (`-nightly` or `-alpha` package version) or a build compiled with the `alpha` feature; normal release builds exclude Observe and refuse developer diagnostic requests.
Compare representative output from scrubbed fixtures and verify normal runs keep development-only controls hidden.
Use developer tooling to verify behavior with reproducible inputs.

Start the desktop or a headless node with `--debug` to record a private local timeline. Each launch prints a random trace ID. Correlate desktop interactions and local service events with accepted chats, tasks, agent sessions, model choices, approvals, interruptions, recovery and machine health. A service streams events to a debug desktop on Unix only when the service itself was started with `--debug`. The desktop passes the flag when launching its service, along with a hidden marker that proves the service is desktop-started. On `trace.off` (`service_not_debug`), the desktop asks that service to restart once, and the service agrees only when it carries the marker and is idle (no unfinished or unreadable run, no sign-in in flight, no other connected desktop or phone). Active work continues, with Retry available to review what a restart would pause. A hand-started, installed, linked or older service is never stopped and keeps its own tracing settings, with host instructions for each platform shown instead. Closing the window leaves service recording active, and an ordinary launch never stops a service or enables tracing. On attachment to an idle local fallback service, a successful Tailscale status check triggers one attempt per launch to restore normal networking. Use [debug-trace](../scripts/debug-trace) to inspect events and gaps by ID, including after an abrupt stop, or `scripts/debug-trace --clean` to delete local traces, skipping those written in the last minute. Keep tracing off by default. Traces record submitted prompts and chat text scrubbed of credential-like patterns by regex (each string capped at 8 KiB, each trace at 32 MiB), and exclude credentials, unsent drafts, raw tool payloads and environment dumps. Each trace start keeps at most the newest 20 traces and removes those older than 14 days. The trace directory must stay private: on Unix an existing directory with group or other access is tightened to `0700` and a symlinked directory is refused. Traces stay outside saved application state and diagnostic uploads. Require a trace event or an explicit reason for skipping each new or changed runtime Rust function.

## New Orbist behavior

<a id="n01"></a>
### N01 · Native, quiet desktop

With two or more enrolled computers, show Device in the Settings title bar on Intelligence, Integrations, Secrets, Projects and Observe. Start the column with “Editing <device>”. Remember the selection when returning from other pages. Use the selected computer for the controls in [N03](#n03), including Codex sign-in. Hide coordinator forms while editing another computer.

Validate new project folders on the computer that owns the workspace. Keep both fields and show the reason inline if registration fails.

Global can open a project, board or project settings by request. Match each tab icon and tint to its center node and glow.

Settings has at most three levels: Settings, a section, then a detail page (a computer, phone, project or automation, or a fixed child such as Personal cloud or Intelligence Models). The header shows the full path, for example `Settings / Devices / Personal cloud`. Each ancestor is a link and the current page is plain text with its real name. Escape goes up one level and closes Settings from a section. The sidebar lists the fixed children of the open section and the one open detail, and marks the current page. [Path, depth, Escape and sidebar checks](../crates/desktop/tests/settings_hierarchy.rs).

Every Settings row shares one grid: icon, label with its hint, and the control at the right edge. Long values wrap inside the card, a long list such as the global skills shows a count and wrapped names, and no two settings in one card share an icon. A section with nothing to list says so and names the next step. [Containment at 1440×900 and the smallest window with long names](../crates/desktop/tests/settings_hierarchy.rs).

Run the desktop in Rust and GPUI. The tray offers Open, Pause all (Resume all while paused) and Quit. Pause all persists across restart and shares its switch with Settings → Automation. Resuming all preserves individual pauses.

Opening restores the window. Pausing leaves running tasks alone. Quit exits the desktop.

Settings → [General](https://github.com/orbister/orbist/issues/116) opens Everyday, Working files, Claude Code policy, Dictation, Updates and Start over. Everyday saves notification choices and registers Start at login on Linux and macOS. Explain unavailable controls (Windows login and Show in dock) in place. Preserve saved choices. Show read-only Claude approval behavior, managed source and count when present, and any Always grants. Keep actions accessible with Tab and Enter and show state without motion or color.

Working files defaults to Forever. Choose 1, 7 or 30 days, or switch keeping off for the next sweep after task closure. Sweep on change and service startup. Only remove clean, unpinned, fully merged task copies with recorded completion times. Keep active, blocked or uncertain copies and never force removal. Updates follow [ADR 0017](adr/0017-release-channels.md) and [N08](#n08). Start over distinguishes Purge task data and Delete all local data from Reset Orbist… and Uninstall Orbist….

From first run, choose Another computer or One already running. Run the copied `orbist --headless request-desktop KEY` command on the home computer. In Settings → Devices there, compare the fingerprint and requested role, then allow or refuse that request. The printed link works only after approval. Paste it on the joining computer to use the views and commands the role permits. Forgetting the key ends its access.
Press F6 to focus the first-mate switcher. Tab between the switcher, motion controls and shortcut help. Enter opens each popover and Escape restores focus to its button. Switch to Global or a project, add a project first mate or manage projects. Motion follows the computer at launch unless Always reduce motion is selected. Either reduced setting makes animation duration zero.
Activity, Tasks, Knowledge, Automation, Crew, Standup notes and Batches are configurable panels. The optional Batches panel starts collapsed and shows grouped delivery progress, holds and pauses. Select a delivery to open its project settings.
At rest show the active first mate, its crew and one composer, with collapsed rails, the pinned global first-mate tab and the chrome defined in the design.
Open and dismiss the card stack, search, Settings and task detail by keyboard and restore focus on return.
Switch among the global and two project first mates by keyboard in most-recently-used order. After switching, restarting and replacing an internal session, each visible conversation continues in place with its own history. Verify that the global and per-project first mates use separate internal sessions.
Create a project through Global, ask for a brief across projects and dispatch work from it. Follow a notification to the right project and decision. Switch back without losing a draft or stopping background work. The brief uses authorized context and the dispatched task appears in the target project with its own instructions and grants.
Keep raw transcript, placement/progress details and logs available on demand.
Keep normal starts, retries, account changes and safe machine handoffs in the record. Group routine completions in a digest and leave unrelated discoveries in the backlog. Immediately surface production incidents, irreversible risk and necessary permission requests. Give the user a working preview of visual changes and an expandable record of checks and review evidence.
A pending user decision exposes one clear action and uses a visual when it helps answer the question. Exercise a tradeoff map for competing options, before/after for a change, a prototype for interaction, a motion preview for timing and a swimlane for handoffs.
Reduced motion and assistive labels convey all states without relying on motion or color.
Use the design's typography, state cues, sizing and figures.

<a id="n02"></a>
### N02 · Transparent horizontal scale without a required VPN

Converge one-line installation, authorized SSH, expiring one-time codes, LAN and Tailscale discovery on the same enrollment and [setup](#n11) flow. Pair an existing machine without reinstalling it. Discovery conveys no trust.

A running headless LAN coordinator prints one `orbist worker --join <code>` command and a terminal QR for the same command without an offer flag or restart. The code expires after ten minutes or one use. Authenticate both TLS fingerprints automatically before delivering the pinned worker offer over TLS. Keep offer secrets out of the command line. See [live pairing and replay](../crates/headless/tests/enrollment.rs) and [expiry and fingerprint checks](../crates/headless/src/run/pairing.rs).

Test both desktop discovery with explicit pairing and headless enrollment. After the user authorizes the target and chooses its profile, install, enroll and verify capabilities without manual configuration edits. From one coordinator with active work, start a headless worker with one command on another network and connect it without a VPN. Complete pairing with a single-use credential scoped to the intended device and role. Reject reuse and attempts outside its scope. An unattended request survives terminal closure. Compare code and key fingerprint on a trusted device before approval. Refuse expired, revoked or mismatched requests.
Pair a second worker on the LAN. Prefer native direct peer-to-peer connections over LAN or private addresses, with optional Tailscale. Block direct connectivity and verify fallback to an authorized end-to-end encrypted relay. Restore the direct path without repeating work or pairing. With relay disabled, queue unreachable work and show why.

Race staggered routes to the same pinned peer, including configured SSH. Require mutual relay proof and keep peer traffic encrypted end to end. Keep the relay until the direct route authenticates and resumes at confirmed progress. A stalled or refused upgrade leaves the working path intact. Persist eligible held commands across restart and retry with their original keys. Fence allocation cleanup by generation. Relay choice leaves storage, backup and votes unchanged.
Distinguish connection, authentication, configuration and freshness. Keep one retry owner per peer. Back off reconnects with capped jitter, reset the delay only after a connection stays up, and cap bursts of reopening a flapping route. After sleep or a clock jump, probe the current path before replacing it and keep it if the probe succeeds. Resume cards by generation and sequence. Reconcile a changed generation by differences after replay, keeping the board visible. Check identity, framing, route choice and cursor handling against shared Rust, Kotlin and Swift vectors.
`orbist --headless status` asks the running coordinator for each member's role, health (connected, unreachable after three missed heartbeats, or retired), last contact and last failure, with a recovery line for unreachable members and `--json` output; without a coordinator it names the state directory.
Verify both system and built-in Tailscale with the existing pairing trust model, including a correct address presenting the wrong identity and a device on another tailnet.

Submit a batch through one composer and observe concurrent work within each worker’s declared capacity. Authenticate current authority before looking up the worker's durable decision for the task and attempt. Bind that decision to the worker and approved input digest. Reject changes. For new orders check assignment, applied profile, grants, local account and workspace, then reserve against pending and live load. Replay prior decisions even when full or draining. Record refusal so a late duplicate cannot start. After a lost reply or leadership change reconcile the same key on the same worker. Only confirmed non-start permits immediate reassignment. If a worker disconnects, keep its last known state visible, continue independent work and reconcile output by task and attempt on return.

Distinguish acceptance, provider start and confirmed outcome. At start record machine, driver, CLI version, model and options, masked account reference, permission mode, applied configuration, workspace and time. Keep this evidence immutable and show unknowns explicitly.
Persist run progress and stop intent. [Reconnect after a coordinator restart](../crates/headless/src/worker/tests.rs) and deliver the pending stop even if the worker missed the original request. Keep “Stop requested” until termination is confirmed. Hold follow-ups and reject a delayed stop for a different run. Reconcile uncertain effects under [N06](#n06).
Track completion separately from parent receipt. Replay unacknowledged preparation, retry and final reports by origin, task, run and sequence. Deduplicate in the durable inbox before waking First Mate once per result. Treat report text as untrusted. Check current authority again before publication. Settle revoked child runs locally as failed without notifying or waking their parent.

Preview runs, pending reports, unique edits, leases, schedules and voter roles before retirement. Drain, wait for runs, resolve dependencies, revoke trust and forget the machine. Resume interrupted stages. Emergency revocation remains immediate. Never wipe or power off the host automatically.
Show [unavailable workers and their reasons](../crates/desktop/tests/n02_fleet.rs) beside project placement choices under [N07](#n07). [Reserve pending orders](../crates/engine/tests/desktop_fleet.rs) against reported free slots. A running provider already counts toward worker load. See [#52 coverage and remaining integration](acceptance.md#remote-work) and [GOAT 2 adoption](goat-adoption.md).

<a id="n03"></a>
### N03 · Effective configuration per computer

The Settings picker scopes Intelligence, Integrations, Secrets, Projects and Observe. Appearance, Keyboard, Devices and local recovery actions hide it. Panels controls the local desktop layout and always hides the picker, including when another computer is selected. This is the owner-approved scope for #218.

Intelligence lets a worker require explicit placement or follow automatic routing within its existing participation policy. A pause or explicit-only policy still wins. Integrations controls access to configured MCP servers as a group for new runs. Preserve Orbist’s approval channel. In Projects, inherit project tool prompts or require Ask before tools on this computer even when a project allows automatic tools.

Secrets shows availability of reviewed Pi vault references on the coordinator and approved system login references on workers. Prefer a reference for automatic selection within existing project grants. Keep explicit pins and project bindings. Never transmit a credential or allow arbitrary reference names. Observe shows the target’s last free-memory reading and controls whether health readings enter debug traces. Quiet keeps health admission, revision verification and security events active.

Identify the target by enrollment key. Omit it for the coordinator. Show state and applied/desired revisions. For Preset and Cap show the effective applied value, winning source, any policy limit and the desired override when set. Toggle the desired override, starting from the effective value when unset. Allow Balanced or Background for Preset and one or two agent slots for Cap. A paused machine stays paused. Explicit machine slot limits take precedence over higher device caps. Without an explicit machine limit, Dedicated, Balanced and Background provide four, three and two local slots respectively. Workers start with one slot and reload verified caps on restart. Offline shows stale data and last contact. Queue edits as “Pending rev N · applies when <device> reconnects” and hold work until verified. Removed devices stay unavailable until another choice. Older peers show “unsupported”. Require device-settings-v3 for remote edits and keep saved v2 Preset and Cap values. Apply optimistic edits, discard superseded replies and re-read on errors. A stale base returns “Edited elsewhere — review”.

Work access permits remote DeviceConfig reads and SetDeviceSetting edits for explicitly allowed key and value pairs. DeviceSignIn requires a local coordinator client. The authenticated fleet session delivers an allowlisted typed snapshot without a forwarding target. Reject arbitrary names, secret values and unsupported combinations. Acknowledge the exact revision after installation.

For a successful driver probe, prefer a complete version line on stdout and accept stderr as a fallback.

Devices installs a revisioned machine policy on the coordinator and verifies the installed value before recording it. Personal follows the host recommendation. Worker defaults to Dedicated within existing project grants. Restricted and revoked profiles hold new work because unrestricted native drivers cannot guarantee isolation. Enrollment never grants credentials or adds project access. [Live installation and restart](../crates/desktop/tests/live.rs).

Configure once and override only differences. [Git-backed Orbist home](adr/0016-orbist-home.md) uses one versioned `.orbist/config.toml` entrypoint with optional relative modules. Migrate older schemas automatically while preserving the original. Reject unknown future versions. Resolve shared defaults, platform, profile, device, account and project in that order. Later layers override individual keys. Explain the winning source, execution target, policy limits and desired and applied revisions. Desktop, CLI and First Mate use the same engine.

On sign-in provision each account automatically. Generate private writable configuration, state and credential paths. Share eligible immutable assets from independently owned, verified local snapshots. Select links or copies automatically. Never link a live checkout or depend on another login directory. Opt in separately to manage standalone harness homes. Preserve local edits on upgrade, repair, removal and rollback.

On the first successful paired home sync, record the approved revision locally. Subsequent syncs accept the same revision or a descendant, including skipped approvals. Use `config sync --trust --once --allow-rollback` to accept an older or divergent history explicitly. Approval history is unsigned. A trusted publisher can still author new content.

In Settings, show each effective setting with the layer that set it. A deployment change asks for confirmation and re-checks that the reviewed revisions are still current before it runs. First run offers copyable read-only `config migrate` previews with a warning that local files may hold private data.

Expose `validate`, `explain`, `diff`, `apply`, `doctor`, `repair` and `rollback` with machine-readable output. One instruction to First Mate previews affected settings and targets and produces one PR. A single device override changes only that machine. Permit a one-device trial before fleet rollout.

From one Devices or project surface, inspect and change machine defaults and per-project settings for harness/account references, credentials, environment, MCP servers, skills, tool versions, permission rules and routing constraints.
Show each effective setting, its source, where it executes and whether the worker has applied its revision.
Managed and local harness limits still apply.
Apply task/project/device preferences only within those limits.
Change a tool version, MCP server, skill and environment setting while a worker is offline and submit a competing edit. Verify the last applied revision stays visible, conflicts have a clear outcome, authorized settings converge on reconnect and dependent work waits for the required revision.

Orbist owns the orchestrator and native CLI drivers. Isolate credentials per account on macOS, Linux and Windows.
Give managed processes private home and configuration paths. Keep unrelated credentials, provider selectors and wrapper session tokens out of probes and MCP children. Preserve only explicitly selected host logins. Never infer the active account from a stale fallback marker.
Resolve drivers from absolute search directories. After a driver change refresh discovery and hold vanished model choices for explicit reselection. Bound stdio frames, reject malformed replies, correlate requests and stop owned children on exit. Distinguish authentication expiry, rate limits and protocol failures before retrying or steering. See [provider recovery](external-providers.md).

- Run Codex through `codex app-server` with a separate `CODEX_HOME` per account. Use Codex sign-in instead of Pi OAuth.
- Run Claude Code with a separate `CLAUDE_CONFIG_DIR` per account.
- Run Antigravity through `agy acp` with a separate `.gemini` per account. Set `--gemini_dir` on every run and `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`. Verify concurrent accounts avoid Keychain collisions on all three platforms.
- Keep Pi for providers without native drivers, API-key providers and custom endpoints. Exercise Grok, Kimi Code, Copilot, OpenCode Go, OpenRouter and Amazon Bedrock.

Run the global first mate, per-project first mates and crewmates on unmodified `agy acp`. Append instructions through `_meta.antigravity.systemPrompt.append` only when ACP `initialize` explicitly reports boolean `true`; otherwise refuse before opening a session or sending a prompt. Runs without configured instructions remain available. Identify Orbist and its version in ACP initialization. On explicit account or access suspension, pause the affected run for user action without retrying or switching accounts. Expose Orbist actions through MCP tools.
Show the tool budget and runtime limits. Check the full first-mate tool set before launch. If it exceeds a limit, report the excess and hold without silently dropping tools.
Steer mid-turn with a concurrent `session/prompt`. If unavailable, issue `session/cancel` and continue with the steering input.

System 1 token optimization is optional. Enabling it requires an API token in the machine vault. `orbist-headless system1-token NAME` reads stdin. Saving a token alone leaves optimization off. Manage System 1 optimization settings (provider and fallback chain, hidden skill routing, tool-output compression, MCP tool pruning and the terse instruction preset) in the same per-computer and per-project configuration surface. When enabled, apply them automatically to Orbist-launched harnesses and expose CLI hook and stdio MCP-proxy entrypoints on the Orbist binary so standalone coding-agent tools on that computer share the same settings and savings ledger.

For a registered workspace, enable standalone coverage in Models → System 1 & Decisions. Use `orbist hook claude UserPromptSubmit`, `orbist hook claude PostToolUse`, `orbist hook codex UserPromptSubmit` or the [OpenCode bridge](../crates/engine/src/execution/orbist-system1.mjs) for `orbist hook opencode execute.after`. Configure a Claude result hook only on [Claude Code 2.1.121 or newer](https://code.claude.com/docs/en/changelog) supporting `updatedToolOutput`. The hook reads one JSON object up to 1 MiB. Invalid or unavailable optimizations leave the tool untouched. Set `ORBIST_DATA_DIR` for a nondefault local service directory.

Use `orbist mcp-proxy -- <command> [arguments...]` for an MCP stdio server. Review a new standalone launch in Orbist before invoking it again. A one-time approval covers the exact executable contents, arguments and workspace. Once the authorized server starts, loss of service leaves the original traffic flowing. See [ADR 0009](adr/0009-system1.md#standalone-adapters).

Switch any first mate, interactive session or crewmate instantly in place from the status bar, composer or CLI. Choose `Auto` for smart distribution (default for crewmates) or `Pinned` for a managed account or the host's `system` login.
Keep the conversation and draft open. Share only non-secret session state where supported. Share Codex `sessions/`, `archived_sessions/`, `AGENTS.md` and non-secret caches across `CODEX_HOME` directories. Carry Claude transcripts across configuration folders. For Antigravity or cross-provider moves, hand off a confirmed checkpoint under [N06](#n06).
Default each multi-account provider, including Antigravity, to `spread` across the user's own accounts. Offer `one_active` per provider to limit execution to one active account at a time.

Authenticate once. Delegate only the required scope and lifetime when supported, or execute remotely at the signed-in host. For a fresh headless login, complete the provider’s browser or device flow on a trusted screen. Verify the intended account and target before binding. Expiry or cancellation leaves no grant.
Use the native vault or a selected external secret manager. Prefer the OS keyring with sealed local files as fallback. A locked keyring must never expose an older copy. Resolve references only for the authorized subprocess. Keep raw values out of model context, tool output, inherited environments of unrelated processes and synced configuration. Lock the vault and verify dependent work waits.
Retry native access after recovery. A locked store, timeout, unreadable record or failed authentication must never authorize key generation. Seal local fallback values per device and name, preserve the authoritative copy through migration and prevent stale credentials from reappearing after removal. Verify that concurrent first use converges on one System 1 spill key.

Import existing local CLI sign-ins without copying live tokens between computers. Credentials remain with the authorized device or secret custodian.
Keep rotating OAuth credentials on one holder. Run work where the credential lives or authenticate afresh. Never transfer OAuth credentials with a lease, task or checkpoint.
For portable OAuth accounts with rotating refresh tokens, allow at most one holder machine. Accept refresh completion only for the current holder, epoch and attempt, including after restart. Transfer the lease atomically only when idle, fence the old epoch and never clone tokens. If the provider cannot safely transfer custody, keep execution at the holder or require fresh authentication.
Keep device-bound accounts (`system`, OS-keychain-only and enterprise-bound sign-ins) on their origin machine. Pull eligible work there.
Prefer running near an existing sign-in. Show accounts once with their eligible machines. Test a separately authenticated account on a second authorized worker and a device-bound account that must stay on its original machine. Withhold a required grant and verify the task routes to an eligible machine or waits. Revoke a device and reject subsequent access, including after reconnect. Ignore delayed installation receipts from a removed worker and keep the pending revision visible.
Revoke a grant, rotate affected credentials and reject stale leases and offline writes on reconnect under [N10](#n10). A remote peer receives account references, environment settings and authority scoped to the approved work. Run the same operation under Personal, Worker and Restricted profiles. Verify Personal can use authorized personal settings, Worker gets settings scoped to its assignment, and Restricted honors the narrower explicit grants.
Use [Environment onboarding](#n11) to provision a missing approved dependency automatically inside the isolated workspace. Withhold consent for a system-level change and verify it waits.
When seeking a new grant to send data or change a trust boundary, show the target machine or service, exact operation and affected data, requested scope and consequence.
Unavailability, denial, timeout, policy change or stale approval must leave the operation unexecuted and preserve queued work for recovery.

<a id="n04"></a>
### N04 · Projects, context and autonomy

Ask Global to create a project from a folder or HTTPS repo and land in its tab. For a name alone, ask once with a folder picker and never search the disk. Save a random color and icon, editable in project settings. Derive missing pairs from the saved project ID.

Create several projects in one workspace and repeat a project name in another. Verify Global briefs, searches, dispatch and memory stay inside the selected workspace and respect project grants.
A project defines a problem and a folder with zero or more repos. Add projects with zero, one and multiple repos. Pin a folder-only project to one folder on one machine. Disable Git actions and cross-machine moves, and verify Git actions in a multi-repo project target the selected repo.
Let users toggle living specification maintenance per project. When enabled, honor the existing layout and keep the living spec and acceptance criteria in the designated repository or directly in a non-Git project folder. Trace a change from its intended outcome to acceptance criteria, verification evidence and an updated spec. Verify a spec edit lands at the configured location. Project instructions are shared in project files and private instructions stay private. When the spec and implementation disagree, inspect code and tests for current behavior and report the discrepancy.
Resume a project after a restart and verify the first mate recalls relevant history automatically. Personal preference learning costs tokens and defaults off. Let the user toggle it independently. A correction can change the current interaction. With learning enabled, deduplicate and bound approved preference context. Repeat a correction and verify the first mate suggests a scoped, reversible preference and cites the corrections as evidence. Persist it only after explicit lasting instruction or approval. Revert it and verify the prior behavior returns. Dismiss a suggestion and suppress repeats until materially new evidence appears. Require explicit approval to promote a preference across projects. A preference never grants permissions.
Distinguish reusable personal preferences from project knowledge. Use code, tests and documentation to check current behavior. Record decisions in the dispatched task’s project even after another project receives work. Recall earlier decisions and failed approaches from task evidence without silently treating them as instructions. A recurring verifiable mistake can prompt a proposed test or CI rule.
Submit a simple fix within existing grants and verify it is completed, checked and recorded without an approval prompt or interrupting card. Submit work that needs broader authority and verify the first mate pauses at the grant boundary.

<a id="n05"></a>
### N05 · One active coordinator and v1 failover

In Devices show the active coordinator, confirmed checkpoint, standby gap and voting witness. Explain blocked elections and how to restore authority. Clear the warning after promotion.
Run standalone with one coordinator. For continuous operation, place the active coordinator and replicated standbys on always-on machines. Close the laptop while work runs and reconnect to the same task, conversation and progress.
In a two-machine fleet, test planned handoff and manual recovery. Fence the old coordinator before the standby takes authority. A former home that returns rejoins as a follower and never takes authority back automatically. If fencing cannot be established, keep promotion blocked.
With three data-bearing voters or two data-bearing machines plus an independent witness, kill the coordinator and verify automatic failover in v1. A majority must authorize a new coordinator and fence the prior coordinator. Only a standby current through the acknowledged task state, requests and approvals may take authority. An independent Cloud witness may cast one vote only. Disconnect it and verify quorum rules still hold. It cannot lead, execute, store task replicas or count as a recoverable copy. Additional workers contribute capacity without increasing the voter count.
Partition the fleet, test a stale standby, and return the old coordinator. A returning coordinator follows the successor, names it when refusing writes and replaces its uncommitted tail with the successor’s log. Verify a minority cannot take authority, promotion waits when no eligible standby exists, and stale authority cannot write or dispatch, even before an offline worker reconnects. At any moment there is at most one writer and recovery produces no duplicate effects.

<a id="n06"></a>
### N06 · Checkpoints and effect recovery

When the parent is held, signed out or exhausted, let running children finish their turn. Hold queued and subsequent turns with the parent name, show one notice and release in order on recovery. Five unconsumed reports also hold launches. [Fleet coverage](../crates/engine/tests/desktop_fleet.rs).

Orbist restarts automatically after a crash or system reboot and automatically resumes interrupted tasks from their latest safe checkpoints. Allow up to three consecutive automatic recoveries of the same run. On the next interruption, show the last confirmed checkpoint or explain that none exists, and offer Retry. The [desktop journeys](../crates/desktop/tests/live_run.rs) cover checkpoint review, effect reconciliation, checkout contention and pre-sleep capture. Reset the count when a turn completes normally. Answering a question or approval does not spend an automatic recovery. Never automatically continue a stopped, settled or waiting-on-user run. Hold uncertain effects until reconciled. Active work continues when the desktop window closes.
Warn on the task card at 80% of a run limit. Stop the owned group after 600 seconds of silence, 1800 seconds without a tool result, file change or checkpoint, or two hours of work (no default wall limit for interactive tasks). Heartbeats only reset silence. Record Stalled or TimedOut and release capacity together. Schedule queued tasks before retries. Spend one recovery per automatic retry and hold the fourth interruption for review.

Move only Git work. Review destination, size and changed paths. Recheck repository identity and destination readiness before activation. Negotiate missing objects, preserve unpushed history, staged, unstaged and untracked edits. Resume verified chunks after interruption and check the complete pack. Reject sensitive paths, escaping links, filters and corrupt data. Restore separately without running hooks. Protect existing edits and roll back failed writes.
Bind the import receipt to the move and successor attempt. Retry lost replies against that import. Verify the restored HEAD, index and files before changing ownership. Leave the source assigned on refusal or pause. Fence the old attempt and commit one successor under the same task. [Replay both orders after reconnect](../crates/headless/src/worker/tests/moves.rs) and verify one provider launch per attempt, with the successor running in the verified checkout.

Keep folder-only recovery local. Refuse a file restore or branch switch while another run uses the same checkout, and offer to rewind the conversation without restoring files. Name the busy runs. Hold new turns during restore and release them on success, failure or process exit. Verify the authorized standby recovers uncommitted Git edits with Cloud backup off. Ordinary task moves and standby replication retain their existing grants. Separately opt in to Cloud backup of uncommitted work and verify restore. Exercise adaptive checkpointing at turn boundaries and before sleep. On Linux, use the logind delay inhibitor to flush local work when the OS announces suspend. Never schedule sleep or wake. Capture the objective, acceptance criteria, completed steps, tool results, provider session reference, file deltas and artifact references without an extra model request. Skip unchanged data and rebuildable caches. On a different provider reconstruct from confirmed evidence when permitted, surface any gap and never claim an exact session resume when the provider cannot supply one. Under healthy links, measure elapsed time from code changes to a recoverable copy against a 10-second target. Show the last safe checkpoint time, capture lag and missed targets in the desktop task record. After a restart, identify the checkpoint used to resume the run.
Persist intent before an external effect and its confirmed result afterward. Acknowledge requests and approvals only after durable recording sufficient to survive the promised failover. A witness vote cannot replace a missing copy of the data. Fail the coordinator after acknowledgement and verify the successor recovers the request, approval scope and consumption state without resubmission. Interrupt an external effect before its outcome is recorded and hold it while its outcome is uncertain. Clear the uncertainty warning when the service confirms absence, without invoking the effect. Reconcile the actual outcome before continuing and verify retries and failover produce no duplicate effect.

<a id="n07"></a>
### N07 · Capacity, quotas and routing

[Quota admission](../crates/engine/src/execution/pools/tests.rs) requires a fresh positive reading on managed accounts and system logins after their first reading. Refresh before expiry (ORBIST_QUOTA_TTL_SECONDS defaults to 120). Hold stale or unknown readings through refresh failure. Two matching auth or quota deaths under 15 seconds within two minutes cool that account for two minutes. Spread equal accounts by active count then stable ID.

Offer independent work to provider cloud and recommend devices for local tools, caches, heavy dependencies or decisions. Honor manual placement. Cloud has shared plan quota and cold provider hardware, no enrollment or vote. Show provider sandbox guarantees and verify returned branches on a device. See [cloud setup](provider-cloud.md).

Participation controls eligibility for fleet placement. Explicit-only requires a pin. Workload controls resource admission, including pinned work. Either pause blocks new fleet placements. Automatic workload follows measured CPU pressure. A manual override persists until reset. [Devices](../design/gpui-redesign/canvas/Set-Capacity.dc.html) accepts positive limits in millicores, MiB, kbps and thousandths of a GPU, minimum battery percent, maximum °C and half-open UTC hours including overnight windows. [Admission and recovery](../crates/engine/src/desktop/machine.rs) run at placement and again before local driver launch.

Apply machine agent slots to desktop dispatch. Allow local settings and task overrides for run and command limits. Agents may only tighten ceilings. Prefer an eligible confirmed resume account while its last turn is younger than the provider cache TTL (default 300 seconds). Explain cold resumes with last input size as estimated extra tokens. Track daily cold resumes, large turns (default 200,000 input tokens) and compactions in usage. At the optional context ceiling stop and hold for review with a card reason.

Exercise the Dedicated, Balanced, Background and Paused machine presets. Verify Orbist recommends and tunes settings as conditions change, honors user overrides and caps for RAM, CPU, disk, network, GPU, battery, thermals and allowed hours, and accounts for agents and builds separately. Measure pressure from live host readings with the agents and builds actually running. Paused machines receive no new work. Explicit-only machines require an eligible pin. Recheck observation age at selection and dispatch, including old drafts on reachable hosts. Reserve slots atomically and recover reservations after restart without double counting. For long work, optional availability weighting uses sufficient worker heartbeat history after quality and before load. Viewer disconnections do not count as worker downtime.
Replay identical placement inputs and verify eligibility and ranking are deterministic, use zero model tokens and prioritize each project's quality preferences among eligible options. When enabled, use the small System 1 decision model only for remaining placement ambiguity outside account selection. Reuse an applicable previous judgment and invalidate it when the task or policy changes. Exercise that path and verify it respects eligibility and project policy. Show which availability, locality, capability, quota, policy or capacity constraint blocked a route. Verify [fleet holds](../crates/engine/tests/desktop_fleet.rs) in Devices and the route explanation. Select [Spread or One at a time](../crates/sim/tests/n03_accounts.rs) per provider.

Unify all System 1 token-saving features under one `Settings → Intelligence → Decisions` configuration with an ordered provider and fallback chain (OpenRouter/TypeSafe Jev, Cloudflare Clef/Clairic, Google Gemini Decision 1 or the cheapest slotted model), governed by [I06](#i06) consent and secret rules. Keep deterministic account selection and worker ranking at zero model tokens while using System 1 for existing decision uses plus complexity and task-family tier routing, hidden categorized skill routing (injecting only prompt-relevant skill descriptions), deterministic command and tool-output compression plus MCP tool-list pruning with optional System 1 span/block extraction (preserving diagnostics, spilling full output for on-demand re-query and failing soft to deterministic rules on any model error) and an opt-in terse instruction preset.
Record estimated subscription tokens saved alongside System 1 tokens and spend in the existing usage ledger ([I03](#i03)) across Orbist runs and standalone CLI hooks.
On a mixed fleet, keep a memory-heavy build off a 4 GB server while allowing light work there. Prefer a capable plugged-in worker over a busy laptop on battery. Apply project priority overrides, preserve interactive capacity and prevent starvation. Reuse sessions and files where compatible with quality and authorization.
Estimate remaining demand and quota resets before selecting a subscription. Prefer outcomes with fewer retries and less context reconstruction when quality is comparable. When a turn moves to another provider or account, carry the original ask, recent turns and command outcomes within the target model's context budget, list what was left out, and never shorten the new prompt. Require sufficient local samples before letting historical estimates influence placement. Feed local measurements and quota usage into routing. Verify they inform subsequent placement and forecasts, and warn before a predicted capacity or quota shortage. Show the affected work, expected reset time and available remedies. Rebalance silently when that prevents disruption. Verify the autonomous backlog runs only after opt-in and leaves a reserve for interactive work, even while the backlog is full.

Apply [Managed service limits](#n09) separately from provider quotas. Count shared account usage and concurrency across workspaces once per run without exposing another workspace’s tasks. Verify [health controls](#n12) constrain placement.
Track headroom per `(account, pool)` and window. Keep Antigravity's `gemini` and `claude` pools separate. Track 5-hour and weekly windows for Codex and Claude, saved Codex reset times, Claude extra usage and pushed rate-limit headers.

Select accounts deterministically in `Auto` with zero model tokens. Require an enabled, signed-in account, matching `Use on` project scope, sufficient pool headroom, no manual cooldown, room under the account concurrency cap and an eligible computer under [N03](#n03).
Exclude accounts reserved for interactive or first-mate work from automatic crew selection. An explicit pin can use the reserve but must pass the other checks.
Rank eligible accounts by burn-adjusted headroom and reset urgency (spend soon-expiring quota first), locality (current holder and warm worktree or session), fewest active runs, account priority, then least recently used. Break remaining ties by stable account ID. Verify concurrent crewmates spread across otherwise equal accounts.

On a quota, rate-limit or auth cut-off, mark the affected `(account, pool)` exhausted until reset. A late sample cannot replenish the pool before reset. In `Auto` or `Pinned` with auto-failover, bind the next turn to the next-ranked eligible sibling and preserve context under [N03](#n03).
In strict `Pinned`, hold and offer one switch action naming the eligible sibling with the most headroom. When the held pool resets, signal the existing router once to resume the held turn. A reset already past at the time of the cut-off cannot schedule a resume, and a resume left pending for 24 hours expires. If none qualifies, explain the hold. Pi quota and rate-limit cut-offs stay unmapped until a live Pi limit error is recorded; Pi limit errors fail as plain provider failures with no sibling failover.

<a id="n08"></a>
### N08 · Public site, installation, mobile release and auto-updates

On each supported desktop platform, one installation command can request enrollment, provision approved dependencies and reconcile the selected profile. Work out of the box with built-in defaults, without a custom repository, GitHub login or model. Report pending approval and verification failures separately from installation success.

Reach the landing page, documentation and generated What's New on one GitHub Pages site.
Install desktop or headless Orbist in one line on macOS, Linux, WSL and Windows. In a terminal the installers ask for the stable or nightly channel, defaulting to stable. `--channel` (`-Channel` on Windows) skips the question, and unattended installs use stable unless it is passed. The Unix installer requires `curl`, `tar`, `awk` and either `sha256sum` or `shasum`. It uses the JSON manifest when `python3` is available and `update-manifest.txt` otherwise. Older releases without this file require `python3`. Windows requires PowerShell 5.1+. On Linux, WSL and macOS, `install.sh --headless` selects a dedicated build without GUI dependencies and keeps the same `orbist --headless` command and installation path. Verify the platform archive checksum before extraction and preserve the installed copy on failure.
Scan a mobile QR code and reach the correct verified store listing, or a readable unavailable fallback while App Store and Google Play listings are not yet published (never placeholder links). Deliver the same release ledger through automated App Store and Google Play test and production tracks with changelogs.
[Linux desktop and headless releases](../.github/workflows/release.yml) support x86_64 and arm64 with glibc 2.31 or newer. Run `orbist --version` without a display to check the installed binary.
Desktop and headless check the [release feeds](adr/0017-release-channels.md) at startup and every six hours. Stable is the default. Nightly takes the highest eligible stable or nightly version, including a stable promotion of the installed nightly. Saved alpha selections map to nightly. Headless accepts `--update-channel` and an explicit `--update-manifest` URL.
In Settings → General, select a channel, check now or opt into automatic installation on this computer. Otherwise show a non-blocking notice with highlights, Update now and Later. Later hides that version and older releases. Package-managed copies and clients without a verification key only notify and link to the release. Direct installs require signed metadata, a matching archive digest and a valid archive signature. Offer restart after installation. Reject downgrades across channels, drain crew safely, preserve in-flight work and verify coordinator and worker versions match before resuming placement. Keep interrupted workers excluded until they report a fresh matching version and channel after recovery.
Linux desktop installs run the staged `--version` before replacement. Report missing libraries, distro package commands and the `--headless` alternative. Install a per-user XDG launcher and icon except on WSL without a display. Unix installers offer one marked PATH block for bash, zsh or fish when needed (`--modify-path` or `--no-modify-path`). With `--yes` or no terminal, print the command without editing profiles. Preview with `--dry-run`. Uninstall removes unchanged integration files and the marked block, preserving user edits.

On this computer only, `orbist clean` lists local state, traces, checkout leases, Orbist keyring entries and autostart registrations. After confirmation, stop the local service and remove those items while keeping the application. `orbist uninstall` also lists and removes the installed application, launcher and icons, invokes the registered Windows uninstaller or prints the package manager command. Both accept `--dry-run` for listing only and `--yes` to skip confirmation. Settings → General → Start over offers **Reset Orbist…** and **Uninstall Orbist…** with scope, cancellation and quit before removal. Preserve project folders, Git checkouts and provider CLI homes. Neither operation is a remote request.

Report failed verification, interrupted restart and rollback in the banner and Settings → General with the running version. Restore the previous executable after a failed health check and block automatic retries of that version. Settings → Devices names workers waiting to confirm the target version and workers requiring manual recovery. After a successful restart, show one dismissible What’s changed notice with highlights and a link to the full notes. Keep the latest successful release, highlights and documentation links in Update history after dismissal.
See the [release plan](release.md) for publication gates and outstanding journeys.

<a id="n09"></a>
### N09 · Cloud providers and migration

For GitHub-compatible intake, configure the home with a private `ORBIST_GITHUB_HOOKS` JSON array such as `[{"name":"east","repository":"org/repo","project":1,"secret":"replace-with-random-secret"}]`. Give each forge its own stable name and unique secret. Expose only `POST /hooks/github/east` through HTTPS to `ORBIST_HOOK_BIND` (default `127.0.0.1:9714`). For the optional Cloudflare Worker route, set the same hooks secret and `ORBIST_HOOK_HOME` to the HTTPS origin of the home. Both verify GitHub’s HMAC-SHA256 over the original body. Use JSON issue and pull request events up to 2 MiB. The home checks repository identity and commits before acknowledging. Redeliver after an interrupted response.

Choose the project and the `issue` or `pull_request` trigger with the action `Send to inbox` and no condition. Each source, project and delivery ID settles once. Settings → Automation → Inbox shows accepted items and refusals. Outside titles and bodies remain display data. Intake creates only a fixed triage task and never launches an agent.

For an [unconnected hosted provider](../crates/desktop/tests/n09_personal_cloud.rs), list missing files under `personal-cloud/<name>/`, ask for a restart and link to [Setup steps](development.md#provider-setup). Show permission or connection failures when applicable. Include Managed setup even when signed out.

Configure [provider vault files and the upgrade driver](adr/0010-personal-cloud.md#production-provisioning-and-sealed-store-contract-137). Choose one primary per workspace in Settings → Devices → Personal cloud. Show the destination and categories before enabling encrypted sync. Link full Managed resources to their lists. Advanced settings can override individual capabilities. Show the effective provider, permissions, limits and status for each. Show the signed-in Orbist provider and identity in both the Devices summary and Personal cloud, with [Sign out](../crates/desktop/tests/live_cloud.rs). Changing the relay alone must leave storage and voting unchanged. No web dashboard. Keep execution on existing computers, including SSH/VPS hosts. Defer all paid compute to v2, including AWS, GCP and Cloudflare.

- **Local** starts embedded without sign-in. Pair peers and sync directly with Orbist services unreachable.
- **Cloudflare** uses scoped authorization to provision Workers and D1 automatically, free tier first. Enable SQLite-backed Durable Objects or R2 only when selected and available. Refuse missing scopes or paid activation, identify affected capabilities and allow safe retry without duplicate resources.
- **Docker** runs one lightweight container with SQLite on a persistent volume. Recreate the container and verify state survives. Both self-hosted options are open source and must work independently of Orbist-operated services.
- **Orbist Managed** targets per account are 3 workspaces, 10 computers, 2 mobile devices, 100 MB encrypted storage and 1,000 webhooks per month. Count each device once across workspaces. Relay use is subject to fair use. Projects, local execution and provider account count are unlimited.

At each limit, show consumption, reset where applicable and ways to free capacity or migrate. Refuse or defer only excess operations. Preserve existing access, local work and queued changes. Never silently delete data or start billing. Retry after capacity returns.

Keep common Orbist services limited to optional SSO and discovery, encrypted relay and the official push gateway. Test provider capabilities separately. Deliver a duplicate webhook to the durable inbox while the coordinator sleeps and process it once on return. Verify fleet health freshness under [N12](#n12) and independent witness behavior under [N05](#n05).

Auto-upgrade compatible self-hosted services unless pinned. Verify backup, health checks and rollback after an interrupted upgrade. Require confirmation for breaking changes. Keep app update preferences under [N08](#n08).

Move a live workspace between providers and back to Local. Preflight capacity and capabilities, obtain consent for changed destinations, copy encrypted state and verify integrity. Pause writes, catch up and verify the final revision before fencing the old authority and enabling the new one. Preserve workspace, device, task and event identities, grants and pending outcomes.

Interrupt before and after cutover. Reject stale writers and resume or roll back with all acknowledged changes under one authority. Block promotion if verification or fencing fails. Retain the source until the user explicitly approves cleanup.

<a id="n10"></a>
### N10 · Identity, sync and recovery

Release builds include GitHub and Google sign-in. Disable [unavailable sign-in choices](../crates/desktop/tests/n10_personal_cloud.rs), explain why and link to [Setup steps](development.md#sign-in-setup). Keep Skip available.

Git owns persistent desired configuration. Distribute approved revisions and runtime state through encrypted sync to authorized targets, including workers without GitHub access. Never turn a synced observation into a competing configuration edit. On reconnect catch up to the newest authorized revision and reject replay or revoked grants. Replace a lost machine by enrolling, restoring and verifying it before resuming work.

At launch explain discovery, sync and recovery. Offer optional GitHub or Google SSO and Skip. [Open the system browser](../crates/desktop/tests/live_cloud.rs) from the trusted local computer. [Remember the verified identity across restarts](../crates/headless/src/service/cloud/production_tests.rs) until sign-out. After Skip, prompt again only when a requested feature needs sign-in. Sign in through GitHub and Google with the same email and verify distinct accounts with no automatic linking. Keep integration grants separate. On a new computer, SSO discovers encrypted workspaces only. Verify no content unlocks until a trusted device, including an opted-in phone, approves the new identity or the owner uses the recovery kit.

Give each workspace an independent key. By default wrap each key for recovery with the account recovery key. Lose every trusted device and use the account recovery kit to restore both default workspaces. Explicitly isolate a third workspace with its own kit and verify account recovery leaves it locked until that kit is supplied. Isolate keys, membership, policies, history and memory per workspace. Explicitly share a provider account reference with limited grants under [N03](#n03).

Use automatic end-to-end encrypted sync between authorized peers for approved snapshots of preferences, tools, instructions, skills and MCP configuration, plus account references, projects, policies, history, checkpoints and usage. Require separate opt-ins for eligible secrets and Cloud backup of uncommitted work. Exclude raw edits from Cloud checkpoints unless backup is enabled. Keep browser cookies, machine capacity limits and caches local. Show synced categories, destinations, last revision, failures and configurable retention. Keep the last confirmed copy visible during a stall and offer retry. After proof, preview the workspace, copy time, destination and local changes at risk. Confirm replacement separately.

Edit different fields offline and merge both on reconnect. Surface incompatible edits for resolution and hold dependent actions. Never broaden grants on conflict. Revoke a device, rotate affected keys and revalidate identity, authority, scope and revision before accepting queued changes. Recheck the caller's authority for the task right before each effect leaves the host, not only when the connection opens. After preparing a workspace, confirm the order with the coordinator before launch. Removing or re-pairing a phone stops its work on the desktop and on each worker at the next poll. Reject stale writes.

In privacy mode disable Orbist-operated services. Verify direct sync and explicitly authorized providers still work. In strict offline mode verify local work with no network traffic, including discovery, providers, push and diagnostics.

On each mobile platform read cached history offline, queue an ask, a schedule change and a decision reply. Show pending status. Reconnect twice across failover and apply each valid action exactly once. Show refusals for expired or superseded decisions.

Take all computers offline. From an authorized phone revoke a lost device, opt into a generic alert when it returns. Show pending actions until delivered. Apply revocations before replay on return. Verify one return alert, no further alerts to the revoked device and no acceptance of its queued writes.

<a id="n11"></a>
### N11 · Environment onboarding

Orbist owns schema, platform and harness adapters, credential custody, installation, enrollment, skill discovery, First Mate skills, MCP and hook lifecycle, synchronization, deployment and recovery. Agent-home selects tool versions, values and secret references, templates, skills, MCP definitions, custom hooks, setup recipes, instructions and device overrides.

In **Settings → Projects → Import agent-home** on the home computer, choose a Git checkout or mixed local installation. Enter the source folder and optionally a new destination. Leave the destination blank for Orbist to choose. Preview shows the warning, up to six entries each for files, profiles and tools, remaining counts and the number of omitted items. Changing the source or installation type, or cancelling, clears the preview and acknowledgment. Import requires a current preview and shows the destination or refusal in the same section.

Import an existing Git agent-home into an Orbist home without reorganizing the source. Preserve manifests, skills, templates and scripts as data. For a mixed local installation warn about private data and ambiguous ownership, preview exclusions and require acknowledgment before writing. Preserve the source and reject destination collisions. Import grants no execution rights.

Detect, reuse, pin, install, update and verify selected coding tools with native adapters. Selecting a new agent provisions it within grants. Reconcile only changed inputs after merge and reconnect. Skip verified steps. Surface drift and preserve the last working snapshot on failure.

Start **Machine setup** to recreate or onboard a computer with a deterministic `SetupSession` and persistent onboarding card. On macOS, Linux and Windows, consent to continuous incremental inventory, change a package and run a manual scan. Inspect, correct or forget machine memory covering environment variables, dotfiles, packages and resources. Stop collection and verify changes stay unobserved.

Default to a synced local Git repository for sanitized configuration. Optionally select private GitHub or an existing agent-home or repository. Preserve its layout, conventions and unrelated edits. Adopt observed inventory only through an explicit PR. Preview impact before publishing and deploy approved changes after merge. Require opt-in for push. Inspect history for secrets, including values embedded in dotfiles. Store references only.

Apply a reusable template with layered project and machine overrides. Explain effective values and platform substitutions. On a clean headless host, bootstrap approved settings natively without a model. Recreate repositories, worktrees and checkpoints under [N06](#n06). Verify paths, versions, permissions and a project check before marking ready.

Proceed within grants without upfront plan approval. Pause only affected steps for privilege, destructive changes or new trust. Interrupt setup, resume without repeating completed work and roll back failed changes without disturbing user edits. Introduce drift and verify continuous repair fixes safe approved changes and leaves ambiguous changes for review.

<a id="n12"></a>
### N12 · Fleet health and maintenance

Show each machine’s desired and applied revision, deployment progress, conflicts, drift and last verified status. Distinguish offline, blocked and failed deployments. Automatically repair safe drift within grants. Offer one-click repair or rollback and show protected edits that need review.

In desktop Devices, select a computer to open its setup session from history. Inspect current and historical health, last contact, resource pressure, optimization recommendations and maintenance outcomes per computer. Disconnect a worker and distinguish stale observations from live readings. Separate service limits from shared provider usage. Apply physical headroom, user ceilings and reservations before ranking, including pinned work. Explain every automatic adjustment and honor overrides under [N07](#n07).

Run an allowlisted heavy command only while the machine has headroom: start it in the background through `StartHeavy`, one job at a time, and hold it above 90% CPU load with `the machine is busy`. The configured `pre` hook vetoes before it starts and the `post` hook runs when it ends. Register the running process under the `heavy` scope so `CheckProcess` can stop a leftover process (only that process, never its group), never a process whose start time or command differs from the record. In Devices, show the heavy gate for this computer (busy or idle with the measured load), the running job with Stop and the last result; refuse every heavy request for remote callers. Apply a named setting to this computer once per revision and read it back before recording the receipt through `ApplySetting`.

Orbist never schedules host sleep or wake. Reject legacy sleep and wake requests. Discard queued power actions on upgrade. Queue work inside and outside allowed hours, unplug a laptop and simulate thermal pressure. Verify power policy, concurrency reductions and deferred maintenance. Drain new dispatch without terminating active work. Record update attempts and actual cleanup outcomes per computer. Reclaim only safe unused caches. Preserve active builds and unrelated processes.

<a id="n13"></a>
### N13 · Proof cards

A proof lets the user trust finished work without running it. A verifier crewmate other than the implementer turns the task's spec into claims, checks each claim against the result and marks it Matches, Mismatch or Unproven. It records what fits the change: a GPUI app journey, a terminal or test cast, a browser walkthrough or the implementer's session. Routing and budgets follow [N07](#n07).

The trigger is a user setting with a per-project override. The default, Ask, offers **Prove it** on a card that needs proof. Other modes prove automatically at PR-ready, only on request, or gate merge until the proof passes or the user waives it.

A proof is a task artifact of kind `proof`: a small video with idle time cut, terminal casts kept as text, and a manifest with each claim's status, start and end time and evidence. The journal holds metadata and digests under [ADR 0018](adr/0018-proof-artifacts.md). Bytes stay on the recording peer by default and reach other devices in verified chunks over direct or relayed connections under [N02](#n02). Optionally they go to the user's own Cloudflare R2 bucket in a private bucket behind expiring signed URLs. Every backend verifies the digest on read. Delete proofs from every backend N days after the PR merges or closes unless pinned.

The desktop viewer shows the video beside the claim steps. Selecting a step seeks to it and playback highlights the current step, at 1×, 2× or 4×. Accept, reject or dispute a claim from the viewer and return the decision to the card. A comment at a time point carries a frame, the claim and the time to the implementer's durable inbox, and the verifier re-proves only the affected claims. The project's autonomy decides whether a Mismatch or Unproven claim starts a fix or raises an attention card.

Verify Ask mode, a different verifier, playback on a second paired device over relay without internet, digest refusal, no public R2 URL, deletion after expiry, seeking, inbox delivery of a timed comment with partial re-proof, both autonomy outcomes, bounded recording overhead and a few-megabyte typical proof. Interrupt recording and upload, then resume or present an explicit recovery state under [N06](#n06). Android recording, the phone viewer, Google Drive storage, automatic PR uploads and redaction are later slices.

<a id="r01"></a>
### R01 · Delivery and reuse

Use the smallest implementation that passes comparable journeys. Keep less reliable alternatives opt-in when the reference already supplies a default strategy. Combine compatible mechanisms as recorded in [GOAT 2 adoption](goat-adoption.md).
Orbist owns its orchestrator and native harness drivers and controls routing, task identity, placement, consent and recovery.
SO is reference only for separating eligibility from ranking, fencing single-holder login leases by epoch and System 1 decider clients. Orbist owns its native Rust System 1 engine and works without standalone `so`, `otherskill` or `tokimi` runtimes, porting needed skill-routing and output-compression behavior selectively under their MIT licenses.
Bind approval to the selected account across restarts. Verify that an unavailable selection yields a refusal and that no other selection launches under the original approval.
Reuse Sorcar's GPUI components, diff and terminal/worktree pieces where compatible.
Use `stablyai/orca` as a reference for worktrees and sessions, instant account switching (`Auto`, `Pinned`, `system`), shared Codex sessions across `CODEX_HOME` directories and mid-turn `agy acp` steering (concurrent `session/prompt` with `session/cancel` and continue as fallback).
Compare Rust behavior against scrubbed, deterministic [task key fixtures](../parity/README.md).
Check applicable licenses before adopting code and keep provenance for reused dependencies.
Port behavior in slices through normal entry points and keep the desktop, home and worker on the same behavior contracts.

<a id="r02"></a>
### R02 · Repository checks

Keep the product spec and its acceptance criteria in this repository. Require the case IDs, acceptance links and design references to resolve. Treat these structural checks separately from passing a product journey.
Use the [repository instructions](../AGENTS.md) and the single `scripts/check` gate.
Run isolated scenario tests where they close a parity or recovery gap.
Keep release, CI and evidence boundaries covered where they protect shipped behavior.
