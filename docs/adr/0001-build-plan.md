# ADR 0001 · Build plan, crate layout and gates

Status: accepted, 2026-12-14.

## Decision

Orbist is built test-first, from connectivity outward, in this crate layout:

| Crate | Owns |
| --- | --- |
| `orbist-domain` | Pure records: projects, tasks, attempts, cards, recovery decisions. |
| `orbist-policy` | Consent, grants, trust profiles, strictest-wins resolution. |
| `orbist-routing` | Deterministic eligibility, ranking and admission. |
| `orbist-protocol` | Versioned wire contracts (home major 16, view floor 15), negotiation, unknown-field tolerance. |
| `orbist-store` | Durable single-writer store, migrations with original preserved, export and reset. |
| `orbist-net` | `Transport` and `PeerIdentity` traits; Tailscale backend through `tailscale-rs`/system `tailscaled`; in-memory backend for simulation. |
| `orbist-fleet` | Coordinator, workers, pairing, enrollment, replication, fencing, failover, checkpoints, effect journal. |
| `orbist-engine` | First mates, crewmates, task lifecycle, inbox, harness adapters, routing calls, consent gate. |
| `orbist-sim` | Deterministic multi-device simulation: virtual clock, tailnets, partitions, kills, restarts. |
| `orbist-desktop` | GPUI 0.3 app with gpui-component 0.13; view models testable headless with `gpui::TestAppContext`. |
| `orbist-headless` | One-command worker and coordinator binary. |
| `xtask` | Repository gates that are code, not prose. |

## Test pyramid

1. Unit tests beside the code for pure rules.
2. Integration tests per crate for each connectivity path first: pairing, identity pinning, wrong tailnet, reuse of credentials, partitions, reconnect.
3. Multi-device end-to-end scenarios in `crates/sim/tests/`, one file per acceptance case (`i01_*.rs` … `r02_*.rs`), driven through the same entry points the desktop and headless binaries use.
4. Real-tailnet scenarios behind `ORBIST_TAILNET=1`, excluded from the default gate.
5. Desktop visual checks: render each designed board state from GPUI, capture it, and have a judge agent compare it to the matching canvas board in `design/gpui-redesign/canvas/`. Verdicts are recorded in `design/gpui-redesign/verdicts/`.

Edge cases for every acceptance case are discovered before implementation and kept in `docs/edge-cases/<case>.md`. Each listed edge case names the test that covers it.

## Gates

`scripts/check` stays the single gate. It adds `cargo xtask` checks that fail on:

- any comment in Rust sources (line, block and doc comments);
- an acceptance case without at least one passing scenario test in `crates/sim/tests/`;
- an edge case in `docs/edge-cases/` without an existing test name;
- ignored tests after the pending list for a case is emptied;
- dependency licenses outside the allowed set.

Workspace lints (`[workspace.lints]`) carry the Clippy denials so every crate inherits them.

## Delivery

Large slices (desktop, engine, fleet) run as Orca orchestration Runs. Smaller slices go through SO. At most two implementers run at once.
