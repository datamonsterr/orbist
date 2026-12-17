# Orbist context

Terms and decisions settled during implementation. The [product spec](docs/product.md) defines behavior; this file records vocabulary and choices.

## Terms

- **Coordinator**: the one machine with authority to write task state and dispatch. Also called the home.
- **Service**: the headless coordinator process that owns agent runs and answers local clients; windows and agent tools are clients of it.
- **Standby**: a replicated data-bearing machine eligible to become coordinator.
- **Witness**: votes in elections, holds no data, never becomes coordinator.
- **Worker**: executes assigned attempts; contributes capacity, not votes.
- **Conversation**: the one durable thread of a navigation target; its session generation changes when a provider session is replaced.
- **Receipt**: the stored result of a principal's request ID, returned again for the same input.
- **Plan**: a versioned graph of steps; a step is released once per revision when every parent succeeded.
- **Operation**: the immutable description an approval binds to; any changed field needs a new decision.
- **Ceiling**: a managed, platform or harness limit that can only make a permission stricter.
- **Effect gate**: the single commit that spends an approval and records the effect intent before any call.
- **Scrubbed**: content with held secrets masked; sinks accept nothing else.
- **Attempt**: one durable execution of a task on one machine. Route changes preserve both IDs. A move creates a new attempt for the same task.
- **Effect journal**: intent recorded before an external effect, confirmed outcome after it.
- **Pairing offer**: a single-use, expiring credential scoped to one device name and role; it carries the pinned home identity.
- **Generation**: the authority term. Devices refuse a home older than the newest they have seen.
- **Fence**: proof that a previous home can no longer write, from its receipt or an operator who checked it is off.
- **Checkpoint**: recoverable copy of an attempt's turn evidence and file changes.
- **Home move**: six ordered, reopenable steps that transfer the home; nobody writes during the stopped copy and startup.
- **Brief**: the projects a principal may read, with the revisions dispatch checks against.
- **Task order**: what an assigned worker receives: attempt, target, instructions and grants.
- **Held task**: a task parked with its reason; it stays queued and launches nothing.
- **Grant**: a policy approval of one exact operation. Once is spent by one effect; Always covers effects with an identical operation until revoked.
- **Notice**: a notification addressed by id and resolved against current state when followed; only the pinned home publishes one.
- **Steering mail**: numbered messages to a running task; the receiver keeps a durable cursor, and switching model discards older generations.
- **Profile**: Personal, Worker or Restricted; it bounds which granted capabilities reach a device.
- **Provisioned tool**: a dependency staged in the workspace and published only after its pinned digest matches.
- **Reuse provenance**: origin, pinned revision, digest, license and capture kind recorded in `parity/reuse.toml`.
- **Ruling**: the gate's stored permission and policy revision for an action; an operation built on an older revision is stale.
- **Verified combination**: a harness, sign-in method and model variant that a probe confirmed; nothing else is offered.
- **Quota window**: the reset period of an allowance. A sample from an older window is ignored and one from the same window can only lower it.
- **Allowance**: Unknown, Stale or Fresh; only a fresh, non-zero one authorizes spending.
- **Route table**: rules from task kind, level and stage to an account pool; preview never consumes a turn.
- **Lesson** and **runbook**: project-scoped taught knowledge; a disabled runbook is not applied automatically.
- **Suggestion**: advice cited by at least two distinct pieces of evidence; dismissal holds until new evidence arrives.
- **Preference**: a lasting behavior change that exists only after an explicit approval receipt; undo keeps the receipt so a replay cannot reinstate it, and it never grants authority.
- **Unresolved usage**: a call without a confirmed result or price; it is listed, never charged.
- **Preset**: Dedicated, Balanced, Background or Paused share of a machine; caps, battery, temperature and hours only tighten it.
- **Registered job**: a process recorded with its start time and command; cleanup terminates only an exact match in scope.
- **Adapter binding**: the journaled machine, account and model an outside launcher must start unchanged; it is confirmed only by a receipt for exactly that tuple.
- **Unreconciled launch**: a binding without a receipt; the launcher is asked before any new launch and the reservation stays held.
- **Delivery**: a forge step under a task grant and a connected forge identity; its recorded result is returned on redelivery without another call.
- **Head**: the latest proposed revision of a change; checks and reviews count only for it, and the author's review never counts.
- **Watchdog**: a replica's count of heartbeat silence; it campaigns when a majority still answers.
- **Device order**: a restart or update sent to one device over its session and settled by the device's report.
- **Scenario test**: a multi-device simulation test in `crates/sim/tests/` that runs a spec journey.
- **Lease**: the one machine allowed to use an imported login, at a given epoch.
- **Release manifest**: the signed description of one version with its channel, minimum supported version, changes and per-target artifacts.
- **Drain**: the wait before an update swaps the executable, while no new work is admitted and running work finishes or saves a checkpoint.
- **Release channel**: `stable` (`vX.Y.Z`) or `nightly` (`vX.Y.Z-nightly.YYYYMMDD.N`); promotion retags a nightly's commit as stable.
- **Attestation**: a worker's fresh, authenticated report of its installed version and channel.

## Decisions

- [ADR 0017](docs/adr/0017-release-channels.md): stable and nightly channels, promotion, feeds and update checks.
- [ADR 0001](docs/adr/0001-build-plan.md): crate layout, test pyramid and code-enforced gates.
- [ADR 0002](docs/adr/0002-tailscale-transport.md): system `tailscaled` LocalAPI transport and pinned identity.
- [ADR 0003](docs/adr/0003-store.md): single-writer `redb` store, migration and reset rules.
- [ADR 0004](docs/adr/0004-engine.md) proposes coordinator orchestration, durable conversations, gated execution and the desktop client.
- A step whose command started but was never confirmed is held until someone resolves it.
- A retry after confirmed non-application keeps the consumed approval and is recorded before the call, so a lost reply holds again.
- Devices negotiate capabilities (consent gate, project grants, steering) and the home records them; a missing one fails closed.
- Task retention removes only closed, unpinned, unblocked tasks; history export is scrubbed and omits receipts.
- Warm attach requires the checkpointed nonce, account, session, workspace and generation; otherwise the gap says to reconstruct.
- [ADR 0005](docs/adr/0005-replication.md): replicated log, elections, fencing, effect journal and checkpoints.
- The effect gate derives permission, staleness, scope and peer trust itself; callers supply only the effect, operation, peer and time.
- An Always grant releases work held on an identical operation.
- The effect journal lives in the engine behind the gate; only gate commit writes an intent, and an unexecuted effect runs only on the operation's pinned device.
- Task commands, heavy tasks, integration calls and browser sign-ins execute through the effect gate.
- A launch is routed once, from journaled facts, to a machine, account and model; the reservation commits with the task order.
- The small model breaks only ties among equally ranked machines, and its valid choice is reused until the task, choices or policy change.

## Remote work decisions

- [Execution](docs/adr/0011-worker-authority.md) keeps one attempt through retries. Only a verified Git move creates a successor under the same task. Folder-only projects stay in one folder on one machine.
- [Host lifecycle](docs/adr/0012-host-lifecycle.md) keeps placement in Orbist's router. Automatic sleep and wake are removed. Legacy commands are rejected.
- [Credentials](docs/adr/0013-credential-custody.md) prefer the OS keyring with sealed-file fallback. Run at the OAuth holder instead of transferring credentials.
- [Optional behavior](docs/adr/0014-optional-context.md) keeps less reliable alternatives opt-in. Personal learning costs tokens, defaults off and uses bounded, deduplicated context when enabled. Living specification upkeep has its own project toggle. Optional System 1 optimization requires a vault token supplied to `system1-token` on stdin.

- [Recovery and liveness](docs/adr/0015-recovery-and-liveness.md) caps automatic recovery at three, resumes pinned turns once at pool reset, keeps one retry owner per peer with on-demand wake pings, and returns a former home as a follower.

[GOAT 2 adoption](docs/goat-adoption.md) records the source of each port and which Orbist mechanisms it extends.
