# ADR 0012 · Reachability, placement and retirement

Status: accepted, 2026-12-16. Supersedes [ADR 0010](0010-personal-cloud.md) on host power actions.

## Context

A route can disappear while the worker keeps running. A sleeping viewer gives no evidence of worker downtime.

## Decision

Keep Orbist pairing, pinned transports, encrypted sessions and the existing router. Use [GOAT 2 path racing, card replay, availability and retirement](../goat-adoption.md) within those boundaries. An unattended request still requires trusted approval. Preserve the working route until authenticated resume. For long work, allow worker history to break ties after quality. Keep explicit-only placement distinct from pausing dispatch.

Remove automatic sleep and wake. Reject legacy commands, including after restart. Retain battery and thermal limits. Drain and resolve retirement blockers before removal. Keep emergency revocation independent.

## Consequences

An unreachable worker can leave requests queued. The owner controls host power. Neither retirement nor disconnection authorizes a wipe.
