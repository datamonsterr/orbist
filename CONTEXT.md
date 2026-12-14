# Orbist context

Terms and decisions settled during implementation. The [product spec](docs/product.md) defines behavior; this file records vocabulary and choices.

## Terms

- **Coordinator**: the one machine with authority to write task state and dispatch. Also called the home.
- **Standby**: a replicated data-bearing machine eligible to become coordinator.
- **Witness**: votes in elections, holds no data, never becomes coordinator.
- **Worker**: executes assigned attempts; contributes capacity, not votes.
- **Attempt**: one durable execution of a task on one machine. Task and attempt identities never change on reroute.
- **Effect journal**: intent recorded before an external effect, confirmed outcome after it.
- **Scenario test**: a multi-device simulation test in `crates/sim/tests/` that runs a spec journey.

## Decisions

- [ADR 0001](docs/adr/0001-build-plan.md): crate layout, test pyramid and code-enforced gates.
