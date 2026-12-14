# Orbist context

Terms and decisions settled during implementation. The [product spec](docs/product.md) defines behavior; this file records vocabulary and choices.

## Terms

- **Coordinator**: the one machine with authority to write task state and dispatch. Also called the home.
- **Standby**: a replicated data-bearing machine eligible to become coordinator.
- **Witness**: votes in elections, holds no data, never becomes coordinator.
- **Worker**: executes assigned attempts; contributes capacity, not votes.
- **Attempt**: one durable execution of a task on one machine. Task and attempt identities never change on reroute.
- **Effect journal**: intent recorded before an external effect, confirmed outcome after it.
- **Pairing offer**: a single-use, expiring credential scoped to one device name and role; it carries the pinned home identity.
- **Generation**: the authority term. Devices refuse a home older than the newest they have seen.
- **Fence**: proof that a previous home can no longer write, from its receipt or an operator who checked it is off.
- **Checkpoint**: recoverable copy of an attempt's turn evidence and file changes.
- **Home move**: six ordered, reopenable steps that transfer the home; nobody writes during the stopped copy and startup.
- **Scenario test**: a multi-device simulation test in `crates/sim/tests/` that runs a spec journey.

## Decisions

- [ADR 0001](docs/adr/0001-build-plan.md): crate layout, test pyramid and code-enforced gates.
- [ADR 0002](docs/adr/0002-tailscale-transport.md): system `tailscaled` LocalAPI transport and pinned identity.
- [ADR 0003](docs/adr/0003-store.md): single-writer `redb` store, migration and reset rules.
- [ADR 0004](docs/adr/0004-engine.md) proposes coordinator orchestration, durable conversations, gated execution and the desktop client.
- [ADR 0005](docs/adr/0005-replication.md): replicated log, elections, fencing, effect journal and checkpoints.
