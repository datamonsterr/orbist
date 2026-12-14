# ADR 0003 · Durable store

Status: accepted, 2026-12-15.

## Decision

`orbist-store` uses [`redb` 5](https://crates.io/crates/redb): pure Rust, no C toolchain, ACID commits and a read-only open mode. `rusqlite` bundled was the alternative; Orbist needs keyed records, not SQL.

- One writer: an exclusive OS lock on `<store>.lock` is held for the life of the store, including migrations.
- Records are JSON under a scope (`devices`, `credentials`, `attempts`), which is also the unit of export, retention and reset.
- Schema: a migration transforms the full record set. It runs on a copy that is synced and renamed over the original, so an interrupted migration leaves the original bytes in place and opening again retries.
- A newer schema is read through a read-only open and refused without writing.
- Reset requires a confirmation value.

## Consequences

- Deleting a device or credential record fails closed: the coordinator then treats the device or credential as unknown.
- Deleting an unfinished attempt binding does not fail closed. A caller of `retain` or `reset` on attempts must first settle them.
- A migration holds all records in memory.
- Network filesystems that do not honour locks are unsupported.
