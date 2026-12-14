# Engine implementation DAG

Follow [ADR 0004](adr/0004-engine.md). Each row targets a few hours for one implementer using the [named tests](edge-cases/README.md), synthetic accounts, recorded responses and deterministic clocks. Rows are in topological order. Run each lane in numeric order, waiting for listed dependencies in the other lane. Same-lane prerequisites are included for clarity. Test IDs are exit conditions, not passing claims. Keep N01 shell, keyboard and figure styling (E01–E03, E14–E19) with the desktop branch.

## File ownership

A01 lands alone. Register engine, workspace dependencies, scope, shared command and order types, module roots and fixture entry points. Leave all new execution paths closed until wired. Then run two lanes.

- A owns conversations, projects, tasks, tools and delivery in `engine/src/work/`, domain, protocol, coordinator writer integration, sim harness and shared manifests, module roots, lockfile and acceptance tracking. A alone edits existing shared source files. A registers B's separate modules at the preceding join. Use separate files for A's scoped preference policy and process cleanup.
- B owns controls and execution in `engine/src/execution/`, routing, headless, xtask and separate policy, fleet and store modules for consent, worker settings, bound execution and accounting. B never edits A's roots. Integrate through the A01 contracts. Each lane owns its test files and fixtures by case across every crate. A takes I01, I04, I05, N01 and N04. B takes I03, I06, N03, N07 and R01.
- Desktop rows require the shell branch to land first. A owns client wiring and work views. B owns separate settings, consent and reuse views. Use the same test ownership split. Keep shared preview and acceptance updates with A at integration. Crate names below omit `orbist-`.

Use fleet test doubles for data-copy and fencing failures until N05/N06 land. Do not enable replicated dispatch on those doubles. Verify scenario rows through `Sim` using independent stores, partitions, kills and restarts, counting actual executor calls. Exercise live adapter support per harness and platform separately from fixture parity. For B13–B15 and B29–B30 repeat the applicable row independently for Claude, Codex, Antigravity, Cursor, Grok and Pi, one host binding per slice. Unsupported combinations must refuse. SO execution stays disabled until exact binding passes.

## Ordered slices

| Slice | Needs | Goal | Crates | Required edge cases |
| --- | --- | --- | --- | --- |
| A01 | – | Bootstrap engine and shared contracts. Reject unusable asks | engine, store, sim, fleet, protocol | I01-E17 |
| B01 | A01 | Resolve strict limits and bind exact inputs and MCP revisions | policy | I06-E02, I06-E05, I06-E06, N03-E02 |
| A02 | A01 | Commit ask, draft and receipt through the coordinator writer | engine, store, fleet | I01-E04, N01-E09 |
| B02 | B01 | Mask nested output and enforce disclosure and sharing settings | engine | I06-E11, I06-E13, I06-E14, I03-E13 |
| A03 | A02 | Persist target histories and accepted text and recording turns | engine, sim, domain | I01-E02 |
| B03 | B02 | Gate hook vetoes and isolate post-hook failure | engine | I06-E03 |
| A04 | A02 | Validate plan edits, tags and unique dependency release | domain | I01-E05 |
| B04 | B03 A02 | Commit one-time spend and intent, reconcile interrupted outcomes | engine, fleet, sim | I06-E04, I06-E08 |
| A05 | A03 | Restore separate conversations, drafts and replacement generations | engine, sim | N01-E04 |
| B05 | B04 | Validate peer and live grant at invocation and secret redemption | fleet, engine, sim | I06-E07, I06-E09, I06-E10 |
| A06 | A04 | Order reports, handoffs and scripted step checkpoints | engine, domain | I01-E09, I01-E10 |
| B06 | B05 | Distribute versioned settings with explicit offline conflicts and receipts | engine, fleet, sim | N03-E03, N03-E04, N03-E06 |
| A07 | A05 B05 | Authorize Global briefs and target dispatch through negotiated messages | engine, protocol, sim | N01-E05, N01-E06, N01-E21 |
| B07 | B06 | Scope credentials and environment by profile, task and pin | engine, sim | N03-E12, N03-E13, N03-E14 |
| A08 | A07 | Resolve notification IDs and stale links across tab closure | engine, sim | N01-E07, N01-E08, N01-E20 |
| B08 | B07 | Stage verified dependencies and reconcile system installation | engine, sim | N03-E15, N03-E16, N03-E20 |
| A09 | A06 B04 | Resume a saved step from one matching inbox answer | engine, sim | I01-E08 |
| B09 | B08 | Hold denied transfers and invalidate changed operations | engine, sim | N03-E18, N03-E19 |
| A10 | A09 A07 | Sequence steering across restart and reject stale or foreign mail | engine, protocol, sim | I01-E07, I01-E15, I01-E16 |
| B10 | B02 | Check fixture origin, canaries, pins and dependency licenses | xtask | R01-E11, R01-E12 |
| A11 | A03 | Preserve pinned histories through scoped retention and export | store, engine | I01-E14 |
| B11 | B10 | Replay pinned TypeScript examples and compare minimal adapters | engine | R01-E01, R01-E10 |
| A12 | A05 | Verify workspace identity on warm attach and report recovery gaps | engine, sim | I01-E11 |
| B12 | B11 A12 | Replay detached and moved worktree cases against Orca behavior | engine | R01-E09 |
| A13 | A07 | Register and remove projects safely, validate explicit Git targets | domain, engine | I04-E02, N04-E02 |
| B13 | B07 | Probe Claude, Codex and Antigravity auth and cancellation with recorded hosts | engine | I03-E01 |
| A14 | A13 | Resolve spec layout, opt-out and shared instruction boundaries | engine | N04-E03, N04-E04, N04-E07 |
| B14 | B13 | Bind file and addressed profiles to reviewed endpoints | engine | I03-E02 |
| A15 | A14 B04 | Publish spec by base digest and recover interrupted writes | engine, store | N04-E06 |
| B15 | B14 | List models and invalidate missing variants across all six adapter fixtures | engine | I03-E04 |
| A16 | A15 A06 | Trace criteria to evidence and inspect discrepancies and incomplete edits | engine, sim | N04-E05, N04-E08, N04-E20 |
| B16 | B15 | Route by kind and stage with pure Preview and upstream comparison | routing | I03-E05, I03-E06, I03-E15 |
| A17 | A05 B07 | Recall scoped history, teach lessons and disable runbooks | engine, sim | I01-E12, N04-E09, N04-E19 |
| B17 | B15 | Validate quota readers, sample order and reset windows | engine, sim | I03-E09, I03-E10, I03-E14 |
| A18 | A17 | Separate corrections, dismissal evidence and test suggestions | engine | N04-E10, N04-E14, N04-E17 |
| B18 | B17 | Deduplicate usage receipts and enforce estimated budget | store, engine, routing | I03-E07, I03-E11 |
| A19 | A18 | Persist explicit approvals, undo and scoped promotion without authority | engine, store, policy, sim | N04-E12, N04-E13, N04-E15, N04-E16 |
| B19 | B18 B04 | Release spent-start holds once across restart | engine, sim | I03-E08 |
| A20 | A09 B05 | Bound command repetition, scope output and enforce grant withdrawal | engine | I01-E13, I05-E01 |
| B20 | B16 B10 | Factor deterministic eligibility and quality ranking, replay SO examples | routing | N07-E06, R01-E02 |
| A21 | A20 | Verify registered process cleanup, heavy task hooks and platform controls | fleet, engine | I05-E15, I05-E16 |
| B21 | B20 | Apply preset caps, power, thermal and hours constraints | routing | N07-E03, N07-E04 |
| A22 | A17 | Resolve instructions and skill precedence and knowledge provenance | engine | I05-E09, I05-E10, I05-E18, I05-E19 |
| B22 | B21 B18 | Forecast resets using measured demand and sample thresholds | routing | N07-E14, N07-E15 |
| A23 | A20 | Recheck MCP and integration availability, search and image access | engine | I05-E08, I05-E11 |
| B23 | B22 B07 | Rank authorized warm sessions, sign-in locality and portable accounts | engine, routing, sim | N07-E13, N03-E09, N03-E10, N03-E11 |
| A24 | A20 | Isolate browser sessions and revoke pending sign-ins | engine, sim | I05-E02, I05-E04 |
| B24 | B23 | Cache residual System 1 judgments and validate proposed choices | routing, engine | N07-E07, N07-E08 |
| A25 | A24 | Fence browser input during human ownership and disconnect | engine, sim | I05-E03 |
| B25 | B23 B06 | Filter by required applied revisions and compatible settings | engine, sim | N03-E05, N03-E07 |
| A26 | A20 | Confine open handles and enforce viewer authorization | engine, sim | I05-E05, I05-E17 |
| B26 | B21 B05 | Authenticate telemetry and place mixed loads by fit and power | fleet, engine, sim | N07-E10, N07-E11, N07-E20 |
| A27 | A26 | Verify chunks, stage artifacts and recover interrupted publication | engine, sim | I05-E06, I05-E07 |
| B27 | B26 B04 | Reserve shared resources and separate slots under concurrent load | engine, sim | N07-E05, N07-E21 |
| B28 | B27 | Age queues, protect interactive reserve and honor pause and opt-in | engine, sim | N07-E02, N07-E12, N07-E18 |
| A28 | A13 B27 | Prepare isolated copies, queue excess and recover disk failure | engine, sim | I01-E06, I04-E14 |
| B29 | B25 B24 B28 B19 | Revalidate exact tuple and refuse disappearing selections before launch | engine, sim | I03-E03, R01-E04, R01-E05 |
| A29 | A28 A06 | Preserve batch siblings and enforce independent review on current head | engine, sim | I04-E03, I04-E05, I04-E06 |
| B30 | B29 B11 | Bind SO execution or refuse unsupported identities before disclosure | engine, fleet, sim | R01-E03, R01-E07 |
| A30 | A29 B05 | Verify forge identity and journal delivery receipts and retries | engine, store, sim | I04-E08, I04-E09, I04-E13, I04-E15 |
| B31 | B30 | Reconcile lost launch receipts before releasing reservations | engine, sim | R01-E06, N07-E19 |
| A31 | A30 A16 B31 | Complete authorized changes through merge and separately gated deploy | engine, sim | I04-E04, I04-E07, N04-E18 |
| B32 | B31 | Rebalance queued work against forecasts without interruption | engine, sim | N07-E17 |
| A32 | A13 B05 | Approve exact default-branch rules and persist pause and tick history | engine | I04-E10, I04-E12 |
| B33 | B31 A10 A08 | Compare desktop client and headless host transitions over fleet | engine, headless, sim | R01-E13 |
| A33 | A32 B31 | Deduplicate authorized issue and PR intake and reject downgraded actions | engine, sim | I04-E11, I04-E16 |
| B34 | A23 A24 B05 | Exercise allowed and denied tools through the common gate | engine, sim | I06-E01 |
| A34 | A08 A12 | Connect draft, capture, history and notification views | engine, desktop | I01-E01, I01-E03, N01-E10 |
| B35 | B32 | Render presets, route reasons, usage and forecast remedies | engine, desktop | I03-E12, N07-E01, N07-E09, N07-E16 |
| A35 | A34 A31 | Group routine updates and surface urgent decisions and evidence | engine, desktop | N01-E11, N01-E12, N01-E13 |
| B36 | B09 B23 | Expose applied settings, account grouping and grant scope | engine, desktop | N03-E01, N03-E08, N03-E17 |
| A36 | A34 A19 | Expose project targets and reversible preference proposals | engine, desktop | I04-E01, N04-E01, N04-E11 |
| B37 | B02 | Preview diagnostic sharing and reject embedded approvals | engine, desktop | I06-E12, I06-E15 |
| A37 | A23 A34 B37 | Distinguish MCP locations and enforce panel and preview boundaries | engine, desktop | I05-E12, I05-E13, I05-E14 |
| B38 | B12 A28 | Compare composer, diff and terminal in the selected copy | desktop | R01-E08 |
