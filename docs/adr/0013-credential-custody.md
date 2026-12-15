# ADR 0013 · Machine credential custody

Status: accepted, 2026-12-16. Supersedes portable OAuth custody in [ADR 0010](0010-personal-cloud.md).

## Context

Moving a rotating refresh token can leave two computers able to refresh the same login. A lease records who may run work.

## Decision

Adopt [GOAT 2 keyring preference and sealed fallback](../goat-adoption.md) inside Orbist's vault. Keep existing account references, grants, lease epochs and scoped process injection. Run where the OAuth credential lives. Require fresh authentication elsewhere. Never send OAuth credentials in an order, move or lease change.

## Consequences

A missing or locked credential can hold work. Fail closed on tampering. On Unix, protect the local sealing key alongside the records. A copy of both is sensitive. On other platforms the fallback still needs keyring access for its master key.
