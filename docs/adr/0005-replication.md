# ADR 0005 · Replication, elections and recovery

Status: accepted, 2026-12-15.

## Decision

`orbist-fleet` replicates store changes as a term-numbered log in the style of Raft, and reuses `orbist_domain::recovery::admit_promotion` for the final promotion check. No consensus crate is adopted: the topology is at most three voters, one of which may hold no data, and promotion needs rules (manual recovery, planned handoff, contested claimants) that the libraries do not model.

- A change is acknowledged once two data copies hold it, or one when the fleet has a single data voter. A witness vote never counts as a copy.
- A candidate needs a majority and a log at least as new as each voter's. A deposed leader may be elected again. A witness remembers the committed position, never data, and never leads.
- With two data voters and a witness, the successor holds authority after failover but acknowledges nothing until a second data copy returns.
- Two machines: planned handoff, or a confirmed manual takeover with a fence receipt or an operator's statement that the old home is off. The old home leaves the data voters until it is readmitted.
- Two claimants of one generation both hold writes until one is chosen and the other fenced.
- A home's `Welcome` carries its generation and standbys. A worker refuses a lower generation and tries the standbys when the home is unreachable or stale.
- External effects record intent through the same durability before the call. An unknown outcome is held, never retried blindly.
- A checkpoint publishes its content and manifest in one change. Repositories travel as a base bundle plus changed files, folders as a content-addressed snapshot.

## Term identity

A generation does not name one writer. Two claimants can hold the same generation (conflicting topologies, or two machines that each believe they are home), and each writes its own entry at the same index. Entries first matched on generation and index alone, so after the claimants were resolved the follower kept the rival's entry, reported it as copied, and the winner committed data only it held. Each entry now records its writer, and a follower matches the previous entry and every appended entry on generation and writer. Entries written before this carry an empty writer and still match each other.

The model did not catch this reliably because its random simulation ran on every core, so each run sampled different traces. Both searches now run on one thread with a fixed seed, and [the model](../../crates/fleet/tests/model.rs) replays the failing trace as a regression test.

## Machine check

The election, log and fence rules are sans-I/O transitions in `orbist_fleet::consensus`. `Replica` persists and links them, and [`stateright`](https://crates.io/crates/stateright) (MIT) drives the same functions in [the model](../../crates/fleet/tests/model.rs): three data voters, two data voters with a witness, two machines and conflicting claimants, with loss, delay, reorder, duplication, kills and restarts. It searches exhaustively to depth 8 and then samples traces to depth 60. This is bounded evidence, not a proof.

An ignored test searches the same four shapes exhaustively to depth 9, then samples 500,000 states from each of four seeds. It takes about twelve minutes in release mode, so it runs in the `model-sweep` CI job rather than the gate. Its first full run found no counterexample, with 542,016 (three data voters), 150,414 (witness), 38,733 (two machines) and 64,927 (claimants) distinct states in the exhaustive part. Depth 10 did not finish for the first shape within nine minutes.

A two-machine takeover relies on the operator's statement that the old home is off. A false statement can split authority, and the model assumes a truthful one.

## Consequences

- Replication, votes, fencing and handoff travel as request and reply frames over `orbist_net::Transport`: memory in simulation, Tailscale, loopback or [keyed LAN and SSH](0008-lan-and-ssh-paths.md) in the headless service. A replica answers only admitted peer names in its own tailnet.
- A standby that hears no leader for 15 seconds, plus 5 per place in the data voter order, campaigns only after a majority of voters answers. The witness never campaigns and two machines alone never elect.
- A standby that takes over headless restores the home from its log and serves device sessions, local requests and runs until it is deposed. Workers learn the standbys from the coordinator's `Welcome`.
- A restarted headless node that still believes it leads asks its peers first. A newer generation makes it follow until it is elected again; a coordinator deposed while serving follows the same way. A stale append reply supplies a leader name for local refusals and device `NotLeader` replies. This hint never changes which home manual recovery must fence. Devices try their pinned standbys.
- A home move carries project files through the replicated log, and the receiver restores and verifies them in a staging directory before the handoff. A replication request larger than a transport frame is sent in parts, up to 512 MiB.
- The log is never compacted and checkpoint content is replicated through it.
- Every write scans its scope's records. This fits current fleet sizes.
- Checkpoints skip ignored files, symlinks and submodules, and bundle the whole history of a new base.

Assignment delivery is a second sans-I/O pair, `orbist_fleet::delivery`, that the device runs and [a second model](../../crates/fleet/tests/model_delivery.rs) drives with offers and withdrawals that are lost, duplicated and reordered: an attempt starts at most once, a withdrawn attempt never runs again and a late withdrawal keeps a completed result.
