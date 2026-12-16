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

Anyone who can push to the home's `main` controls the executables used by managed accounts following that branch. Hooks and MCP commands resolve through `PATH`. Review the effective configuration and assets before authorizing `follow` or `sync` with `--trust`. That authorization covers future revisions. The CLI uses separate `--inherit` and `--install-tools` flags. The installer's `--trusted-home` enables both.

The receiver records the highest sequence and content digest per authenticated home before provisioning. It rejects older sequences, different content at the same sequence and unsequenced replies. Identical retries allow recovery after a failed apply. Local rollback leaves this record intact. A compromised publisher can still assign a higher sequence to malicious content.

Approved snapshots and receipts contain plaintext configuration. Unix uses private directories and files. Windows inherits the parent ACL, so use a private state directory. Keep credentials in the credential store. The Antigravity archive digest detects corruption. The vendor supplies both the URL and SHA-512 digest, so a compromised vendor could replace both.
