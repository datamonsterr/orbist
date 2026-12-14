# Acceptance map

The [product spec](product.md) defines what must pass. Each row points to the current evidence and the journey needed to establish product behavior. A design, a schema entry or an isolated Rust test cannot establish end-to-end parity. The [inventory](infinitary-coverage.md) ties inherited cases to their upstream sources.

| Case | Evidence available in this repository | Required verification |
| --- | --- | --- |
| [I01](product.md#i01) | [Task key replay](../crates/domain/tests/split_task_key_oracle_replay.rs) covers parsing only | Submit work, interrupt the session, resume the same task and inspect its history. |
| [I02](product.md#i02) | [Canvas](../design/gpui-redesign/canvas/canvas.json) and [preview](../design/gpui-redesign/orbist.html) | Navigate the native stage and review cards by keyboard and with reduced motion. |
| [I03](product.md#i03) | [Machine selection](../crates/routing/src/lib.rs) | Exercise provider identities, quotas, model choices and binding under account changes. |
| [I04](product.md#i04) | [Repository selection](../crates/domain/src/projects.rs) | Replay an automation and verify one authorized delivery, including the hold path. |
| [I05](product.md#i05) | [Integration design](../design/gpui-redesign/canvas/Set-Integrations.dc.html) | Run local and addressed MCP tools, isolate browsers and verify artifact access. |
| [I06](product.md#i06) | [Permission matrix](../crates/policy/src/lib.rs) | Attempt revoked and stale operations through every execution adapter. |
| [I07](product.md#i07) | [Devices design](../design/gpui-redesign/canvas/Set-Devices.dc.html), [iOS sample](../ios/Infinitary/InfinitaryUITests/PhoneJourney+Sample.swift), [Android sample](../android/app/src/androidTest/kotlin/com/orbist/app/journeys/SampleJourney.kt) and [trust and takeover tests](mobile.md#verification) | On both platforms pair a phone and worker, switch Global/projects, reject revoked access and unsupported actions, move the home and recover progress after failover. Track [Android gaps](mobile.md#parity-gaps). |
| [I08](product.md#i08) | [Protocol inventory](infinitary-coverage.md) and [offline mobile checks](../scripts/check-mobile) | Round-trip supported wire versions and recover an interrupted Orbist upgrade. |
| [I09](product.md#i09) | [Observe design](../design/gpui-redesign/canvas/Set-Observe.dc.html) | Inspect a scrubbed diagnostic export and ensure development controls stay hidden in release builds. |
| [N01](product.md#n01) | [Tab model](../crates/domain/src/projects.rs) and [interactive reference](../design/gpui-redesign/orbist.html) | Switch among Global and two projects, follow a notification and restore each conversation after restart. |
| [N02](product.md#n02) | [Worker eligibility](../crates/routing/src/lib.rs) | Join two real workers, reject reused enrollment and continue work when the laptop sleeps. |
| [N03](product.md#n03) | [Permission resolution](../crates/policy/src/lib.rs) | Test all trust profiles, configuration conflicts, isolated installation and revocation while disconnected. |
| [N04](product.md#n04) | [Project model](../crates/domain/src/projects.rs) | Verify folder-only and multi-repository work, saved instructions, preference approval, dismissal and undo. |
| [N05](product.md#n05) | [Promotion policy](../crates/domain/src/recovery.rs) over supplied election evidence | Partition voters, fail the coordinator, restart the previous leader and prove only one can commit or dispatch. |
| [N06](product.md#n06) | [Effect recovery policy](../crates/domain/src/recovery.rs) | Kill a worker before and after a side effect. Compare files and assert a single confirmed effect after recovery. |
| [N07](product.md#n07) | [Resource admission](../crates/routing/src/lib.rs) | Measure actual machine limits, reservations, quota forecasts and token use during contention. |
| [N08](product.md#n08) | [Release plan](release.md), [ledger CLI tests](../scripts/release_notes_test.py), [mobile identity checks](../scripts/check-mobile) and [mobile release workflow](../.github/workflows/mobile-release.yml) | Deploy Pages, install verified binaries, scan each QR on a device and verify the store listing, install test builds from TestFlight and Google Play, promote approved builds and exercise upgrade, drain, fleet mismatch, rollback and notification deduplication. |
| [R01](product.md#r01) | [Recorded examples](../parity/README.md) and [source references](../README.md) | Re-record against the pinned fork and verify adapters refuse unauthorized rerouting before launch. |
| [R02](product.md#r02) | [Local gate](../scripts/check) and [CI](../.github/workflows/ci.yml) with separate [Android](../.github/workflows/mobile-android.yml) and [iOS](../.github/workflows/mobile-ios.yml) builds | Check every independent failure is reported, tests run once and broken spec or design references fail CI. |

When adding a capability, link the owning tests here. Include the exact exercised scenario and its results in the pull request. Require the relevant journey before claiming the feature is shipped. Keep credentials, real user data and session transcripts out of fixtures.
