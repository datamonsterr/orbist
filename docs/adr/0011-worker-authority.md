# ADR 0011 · Worker authority and task moves

Status: accepted, 2026-12-16. [Verification](../acceptance.md#remote-work) in progress.

## Context

A worker can start a provider before the reply reaches the coordinator. Reconnecting, promoting a standby and moving a task have different effects on execution authority.

## Decision

Combine [GOAT 2 admission, report replay and handoff](../goat-adoption.md) with Orbist's coordinator terms, durable attempts, effect journal and Git checkpoints. Revalidate authority before replaying the worker's decision. Preserve the attempt through route changes and lost replies. Count pending and running work together. Stop by run and confirm termination separately. Deduplicate reports before parent delivery.

Require verified Git restoration before committing one successor. Keep a folder-only project in one folder on its original machine. This supersedes folder moves in [ADR 0010](0010-personal-cloud.md).

## Consequences

Silence can delay work. It cannot authorize another launch. A folder snapshot can support local recovery but cannot establish shared Git identity for a move.
