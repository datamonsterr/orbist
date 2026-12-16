# ADR 0015 · Bounded recovery, on-demand liveness and follower return

Status: accepted, 2026-12-16. Qualifies [ADR 0011](0011-worker-authority.md) and [ADR 0012](0012-host-lifecycle.md).

## Context

[GOAT 2 and t3code](../goat-adoption.md) recover interrupted runs, resume after usage limits, supervise reconnects and reclaim authority for a returning home. Orbist needs the safety parts without loops, idle relay traffic or a second scheduler.

## Decision

Allow three consecutive automatic recoveries of a run, then ask the user to review and retry. Answering a question never spends the budget. Resume a strict `Pinned` turn once through the existing router when its pool resets.

Give each peer one retry owner. Measure stability on the monotonic clock. After sleep or a clock jump, ping the current watch path and keep it only if the home answers in time. Send no periodic heartbeats on idle paths.

A former home that returns rejoins as a follower. Authority moves back only through an explicit handoff, so Orbist adopts no automatic reclaim or hold-down.

## Consequences

A crash-looping run stops after three attempts and stays reviewable. Wake detection costs one round trip per wake instead of steady relay traffic. Older homes that ignore the ping fall back to a fresh watch on the same route. Returning to the original home requires a planned handoff.
