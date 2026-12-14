# ADR 0005 · Replication, elections and recovery

Status: accepted, 2026-12-15.

## Decision

`orbist-fleet` replicates store changes as a term-numbered log in the style of Raft, and reuses `orbist_domain::recovery::admit_promotion` for the final promotion check. No consensus crate is adopted: the topology is at most three voters, one of which may hold no data, and promotion needs rules (manual recovery, planned handoff, contested claimants) that the libraries do not model.

- A change is acknowledged once two data copies hold it, or one when the fleet has a single data voter. A witness vote never counts as a copy.
- A candidate needs a majority and a log at least as new as each voter's. A witness remembers the committed position, never data, and never leads.
- With two data voters and a witness, the successor holds authority after failover but acknowledges nothing until a second data copy returns.
- Two machines: planned handoff, or a confirmed manual takeover with a fence receipt or an operator's statement that the old home is off. The old home leaves the data voters until it is readmitted.
- Two claimants of one generation both hold writes until one is chosen and the other fenced.
- A home's `Welcome` carries its generation and standbys. A worker refuses a lower generation and tries the standbys when the home is unreachable or stale.
- External effects record intent through the same durability before the call. An unknown outcome is held, never retried blindly.
- A checkpoint publishes its content and manifest in one change. Repositories travel as a base bundle plus changed files, folders as a content-addressed snapshot.

## Consequences

- Replicas are linked in process. Replication and votes over `orbist_net::Transport` are not built, so headless runs a standalone home.
- The log is never compacted and checkpoint content is replicated through it.
- Every write scans its scope's records. This fits current fleet sizes.
- Checkpoints skip ignored files, symlinks and submodules, and bundle the whole history of a new base.
