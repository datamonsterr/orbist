# Acceptance map

The [product spec](product.md) defines what must pass. Each row points to the current evidence and the journey needed to establish product behavior. A design, a schema entry or an isolated Rust test cannot establish end-to-end parity. The [inventory](infinitary-coverage.md) ties inherited cases to their upstream sources.

| Case | Evidence available in this repository | Required verification |
| --- | --- | --- |
| [I01](product.md#i01) | [Task key replay](../crates/domain/tests/split_task_key_oracle_replay.rs) covers parsing only | Submit work, interrupt the session, resume the same task and inspect its history. |
| [I02](product.md#i02) | [Canvas](../design/gpui-redesign/canvas/canvas.json) and [preview](../design/gpui-redesign/orbist.html) | Navigate the native stage and review cards by keyboard and with reduced motion. |
| [I03](product.md#i03) | [Machine selection](../crates/routing/src/lib.rs) | Compare model lists, `Use on`, quota resets, usage reports, estimates, budget holds and level/stage route explanations across Active, Preview and Upstream. Bind Antigravity to Global, a project first mate and a crewmate. Switch accounts and verify the selected identity. |
| [I04](product.md#i04) | [Repository selection](../crates/domain/src/projects.rs) | Replay an automation and verify one authorized delivery, including the hold path. |
| [I05](product.md#i05) | [Integration design](../design/gpui-redesign/canvas/Set-Integrations.dc.html) | Run local and addressed MCP tools, isolate browsers and verify artifact access. |
| [I06](product.md#i06) | [Permission matrix](../crates/policy/src/lib.rs) | Attempt revoked and stale operations through every execution adapter. |
| [I07](product.md#i07) | [Devices design](../design/gpui-redesign/canvas/Set-Devices.dc.html) | Pair a phone and worker, move the home and reconnect to the same progress. |
| [I08](product.md#i08) | [Protocol inventory](infinitary-coverage.md) | Round-trip supported wire versions and recover an interrupted Orbist upgrade. |
| [I09](product.md#i09) | [Observe design](../design/gpui-redesign/canvas/Set-Observe.dc.html) | Inspect a scrubbed diagnostic export and ensure development controls stay hidden in release builds. |
| [N01](product.md#n01) | [Tab model](../crates/domain/src/projects.rs) and [interactive reference](../design/gpui-redesign/orbist.html) | Switch among Global and two projects, follow a notification and restore each conversation after restart. |
| [N02](product.md#n02) | [Worker eligibility](../crates/routing/src/lib.rs) | Join two real workers, reject reused enrollment and continue work when the laptop sleeps. |
| [N03](product.md#n03) | [Permission resolution](../crates/policy/src/lib.rs) | Test trust profiles, conflicts, isolated installation and offline revocation. Run concurrent isolated Codex, Claude and Antigravity sign-ins on all three platforms and verify Pi coverage. Import locally, switch `Auto`/`Pinned`/`system` in place and check session or checkpoint continuity. Reject busy lease transfers, stale epochs and device-bound moves. Exercise both first-mate scopes and crew on unmodified `agy acp`, including prompt append, MCP budget overflow, concurrent steering and cancel-and-continue. |
| [N04](product.md#n04) | [Project model](../crates/domain/src/projects.rs) | Verify folder-only and multi-repository work, saved instructions, preference approval, dismissal and undo. |
| [N05](product.md#n05) | [Promotion policy](../crates/domain/src/recovery.rs) over supplied election evidence | Partition voters, fail the coordinator, restart the previous leader and prove only one can commit or dispatch. |
| [N06](product.md#n06) | [Effect recovery policy](../crates/domain/src/recovery.rs) | Kill a worker before and after a side effect. Compare files and assert a single confirmed effect after recovery. |
| [N07](product.md#n07) | [Resource admission](../crates/routing/src/lib.rs) | Measure machine limits, reservations and per-pool window forecasts. Replay eligibility and ranking with zero tokens under contention. Compare `spread` and `one_active`. Force quota, rate-limit and auth cut-offs. Verify pool recovery at reset, next-turn continuity with auto-failover and one named switch on strict pin. |
| [N08](product.md#n08) | [Release plan](release.md) and [ledger CLI tests](../scripts/release_notes_test.py) cover publication contracts | Deploy Pages, install verified binaries, scan store QRs, promote test builds and exercise upgrade, drain, fleet mismatch, rollback and notification deduplication. |
| [R01](product.md#r01) | [Recorded examples](../parity/README.md) and [source references](../README.md) | Re-record against the pinned fork. Run discovery and execution through Orbist’s orchestrator and drivers without SO. Verify unavailable selections fail before launch without unauthorized rerouting. |
| [R02](product.md#r02) | [Local gate](../scripts/check) and [CI](../.github/workflows/ci.yml) | Check every independent failure is reported, tests run once and broken spec or design references fail CI. |

When adding a capability, link the owning tests here. Include the exact exercised scenario and its results in the pull request. Require the relevant journey before claiming the feature is shipped. Keep credentials, real user data and session transcripts out of fixtures.
