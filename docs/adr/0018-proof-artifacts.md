# ADR 0018 · Proof artifacts and storage backends

Proposed 2026-12-17. Implements [N13](../product.md#n13).

## Context

Proof cards need videos, casts and claim manifests that every paired device can open. Task artifacts already record a confined file in the journal with a content digest and move it between peers in digest-checked chunks. They allow one artifact per task, read the whole file into memory and have no remote storage or expiry.

## Decision

- **Reuse task artifacts.** A proof is a task artifact, not a separate store. The journal key becomes `artifact/{task}/{kind}/{id}`; the existing `artifact/{task}` entry reads as kind `file`.
- **Metadata in the journal, bytes on a backend.** The record holds name, digest, size, `backend`, `pinned` and `expires_at`. Backends are `Local { peer }` (default), `R2 { bucket, key }` in the user's own Cloudflare account, and later `Drive { id }`. Readers verify the digest whatever the backend.
- **Streaming.** Snapshot and read in chunks instead of loading the whole file. The viewer seeks with byte ranges.
- **R2.** Private buckets only, reached through short-lived signed URLs. Credentials come from the user's Cloudflare sign-in and stay under existing credential handling.
- **Retention.** `expires_at` is set N days after the PR merges or closes. After-merge actions delete expired, unpinned proofs from the backend, then the journal entry.

## Consequences

Older peers keep reading single-file artifacts. Proof bytes never pass through Orbist services. A proof on an offline local peer is unavailable until the peer returns or the user chose R2.
