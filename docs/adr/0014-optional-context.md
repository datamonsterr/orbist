# ADR 0014 · Optional context and token spending

Status: accepted, 2026-12-16. Qualifies [ADR 0009](0009-system1.md).

## Context

Personal learning adds prompt tokens. Maintaining a project's specification changes files. Users need independent control over these choices and model spending.

## Decision

Default personal learning off. On opt-in, combine Orbist's scoped approval and evidence rules with [GOAT 2 context limits](../goat-adoption.md). Deduplicate approved preferences and reserve space for required instructions first. Let users toggle living specification upkeep per project.

Keep System 1 token optimization optional. Require a vault-backed API token before enabling. Read it from stdin with `orbist-headless system1-token NAME`. Saving the token does not enable the feature.

## Consequences

Keep the established reference strategy as default when an alternative is less reliable. Offer the alternative only by opt-in. Deterministic ranking remains available without model spending. Preferences never grant access.
