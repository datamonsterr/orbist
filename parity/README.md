# Task key parity

`split-task-key/cases.jsonl` records Infinitary's `splitTaskKey` from `src/shared/taskKeys.ts` at commit `9a264649d50f83aa83a28be23c86149672cfe161`. The pinned repository and tool versions are in [`infinitary.lock`](infinitary.lock). The Rust port derives from that MIT-licensed implementation. The existing [Infinitary MIT license](../notices/infinitary-MIT.txt) carries the copyright and permission notice for redistribution. The repository also includes the [upstream notice](../notices/infinitary-NOTICE.txt).

```sh
cargo test --offline --locked -p orbist-domain --test split_task_key_oracle_replay
```

Cargo replays the checked-in JSONL without Node. To re-record or compare against a new recording, put Node 24 and npm on `PATH` and set `INFINITARY_DIR` to a local repository containing the pinned commit.

```sh
INFINITARY_DIR=/path/to/infinitary-apps scripts/record-parity
INFINITARY_DIR=/path/to/infinitary-apps scripts/record-parity --check
```

Following Sorcar's parity method, the script reads the pinned Git blob, writes bridge metadata for the single export, and runs `rust-anything record --inputs … --count 0` in a fixed time zone and locale. It normalizes paths in the resulting fixture. npm installation, the extracted TypeScript, and recording intermediates are confined to a temporary directory.

[`reuse.toml`](reuse.toml) records the origin, revision, digest, license and capture kind of every file here, and the notices for reused code. `cargo --locked xtask reuse` rejects untracked, changed, live-captured or credential-bearing evidence and licenses outside `deny.toml`.
