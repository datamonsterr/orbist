# ADR 0016 · Git-backed Orbist home

Proposed 2026-12-16. Extends [N03](../product.md#n03) and [N11](../product.md#n11).

## Context

An offline worker needs the last approved configuration even if it cannot reach GitHub. Independent edits in Git, encrypted sync and per-account files make ownership and recovery ambiguous.

## Decision

Resolve one reviewed Git tree through the setup engine. Load `.orbist/config.toml` and its modules, resolve target layers, validate policy and render native files. Compare the verified snapshot with the last deployment and current disk contents before changing a file. Keep account writes private. Only approved assets can enter shared storage.

First Mate proposes a scoped diff through one PR. Merge advances the desired revision. An authorized coordinator can stage one device, then distribute approved inputs through encrypted sync. Workers report applied revisions independently. Inventory remains evidence until explicit adoption. Built-in defaults cover installations without a repository.

## Alternatives

A second writable sync store needs cross-store conflict resolution and weakens review. Linking directly into a checkout lets an uncommitted edit affect every running agent. Independent account copies make revocation and upgrades depend on manual coordination.

## Consequences

Offline operation requires retained snapshots and separate release and application records. Rollback restores local managed files and leaves Git history intact. A permanent reversal uses a reviewed revert. A changed user file blocks replacement. Imported scripts remain inert until separately authorized.

Trusting a home (`--trusted-home`, `--trust`) is one grant. It covers hooks, MCP entries, tool installs, inheritance and every later `follow` or `sync` revision. Anyone who can push to the home's `main` therefore controls the executables that run for every managed account, and hook and MCP executables resolve through `PATH`. Sync refuses an older or forged snapshot through a per-peer sequence, so a stale paired home cannot reintroduce an earlier revision.
