# Task key fixtures

The [split-task-key fixtures](split-task-key/) and Rust port derive from `splitTaskKey` in [Infinitary](https://github.com/infinitary-labs/infinitary-apps) (`src/shared/taskKeys.ts`). See the [MIT license](../notices/infinitary-MIT.txt) and [upstream notice](../notices/infinitary-NOTICE.txt).

Replay the checked-in JSONL with `cargo test -p orbist-domain --test split_task_key_oracle_replay`.

[`reuse.toml`](reuse.toml) records the origin, revision, digest, license and capture kind of every file here, and the notices for reused code. `cargo --locked xtask reuse` rejects untracked, changed, live-captured or credential-bearing evidence and licenses outside `deny.toml`.
