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

## Trust scope

`--trusted-home` and `--trust` grant executables in one step. That covers hooks, MCP servers and tool installs resolved through `PATH`. The grant also covers every later follow or sync revision. Anyone who can push to the home's `main` controls hooks and MCP for every managed account, so protect that branch like a release branch. The agy SHA-512 comes from the same vendor manifest as the download. It detects corruption only and does not defend against a compromised vendor.
