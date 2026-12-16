# Edge cases by acceptance case

These are planned tests. A row describes an observable result and does not establish passing coverage. See the [product spec](../product.md), [acceptance map](../acceptance.md), [pinned inventory](../infinitary-coverage.md) and [GPUI guide](../../design/gpui-redesign/design.md).

| Case | Unit | Integration | Scenario | Tailnet | Platform | Visual | Total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [I01 · Ask, delegate and resume](i01.md) | 1 | 9 | 7 | 0 | 0 | 1 | 18 |
| [I02 · Cards, stage and keyboard](i02.md) | 0 | 7 | 4 | 0 | 0 | 7 | 18 |
| [I03 · Accounts, routing and usage](i03.md) | 2 | 12 | 11 | 0 | 1 | 1 | 27 |
| [I04 · Projects, delivery and automation](i04.md) | 0 | 7 | 9 | 0 | 0 | 1 | 17 |
| [I05 · Tools, knowledge and integrations](i05.md) | 0 | 15 | 6 | 0 | 0 | 1 | 22 |
| [I06 · Permission, consent and privacy](i06.md) | 2 | 23 | 8 | 0 | 0 | 1 | 34 |
| [I07 · Devices, phones and recovery](i07.md) | 0 | 23 | 17 | 1 | 2 | 1 | 44 |
| [I08 · Saved data and published compatibility](i08.md) | 1 | 14 | 6 | 0 | 0 | 1 | 22 |
| [I09 · Diagnostic and evaluation tools](i09.md) | 0 | 8 | 5 | 0 | 0 | 1 | 14 |
| [N01 · Native, quiet desktop](n01.md) | 0 | 8 | 7 | 0 | 0 | 8 | 23 |
| [N02 · Transparent horizontal scale without a required VPN](n02.md) | 0 | 11 | 11 | 3 | 1 | 1 | 27 |
| [N03 · Effective configuration per computer](n03.md) | 9 | 26 | 43 | 0 | 6 | 6 | 90 |
| [N04 · Projects, context and autonomy](n04.md) | 0 | 12 | 8 | 0 | 0 | 2 | 22 |
| [N05 · One active coordinator and v1 failover](n05.md) | 2 | 9 | 22 | 0 | 0 | 1 | 34 |
| [N06 · Checkpoints and effect recovery](n06.md) | 0 | 8 | 25 | 1 | 1 | 5 | 40 |
| [N07 · Capacity, quotas and routing](n07.md) | 13 | 22 | 31 | 0 | 0 | 4 | 70 |
| [N08 · Public site, installation, mobile release and auto-updates](n08.md) | 0 | 10 | 19 | 0 | 14 | 0 | 43 |
| [N09 · Cloud providers and migration](n09.md) | 2 | 15 | 10 | 0 | 0 | 0 | 27 |
| [N10 · Identity, sync and recovery](n10.md) | 7 | 22 | 10 | 0 | 0 | 0 | 39 |
| [N11 · Environment onboarding](n11.md) | 1 | 11 | 5 | 0 | 0 | 0 | 17 |
| [N12 · Fleet health and maintenance](n12.md) | 1 | 7 | 5 | 0 | 0 | 0 | 13 |
| [R01 · Delivery and reuse](r01.md) | 0 | 10 | 11 | 0 | 2 | 1 | 24 |
| [R02 · Repository checks](r02.md) | 0 | 12 | 3 | 1 | 0 | 0 | 16 |
| **Total** | 41 | 301 | 283 | 6 | 27 | 43 | 701 |

Counts include the pending [System 1](../adr/0009-system1.md) and [personal cloud](../adr/0010-personal-cloud.md) plans. The `scenario` layer denotes a multi-device simulation. A `Planned test` names a future target. Move its row into the main table under `Test` when the Rust target exists. The scenario checker resolves every `Test` reference and recognizes pending Rust tests by `#[ignore = "pending CASE-E##"]`. `--require-all` accepts a documented pending scenario for a new case. `--no-pending` rejects pending rows in every layer. Neither mode counts documentation-only plans as executable coverage.

Run each listed variant independently, changing one fault or boundary at a time. For inherited cases, parameterize by the mapped inventory rows, supported platforms, versions and build channels. Compare allowed results and refusals with the pinned behavior, subject to Orbist’s explicit changes. Use synthetic accounts, secret canaries and recorded service responses.

Unit rows exercise pure rules through the named test targets. Integration rows isolate one crate. Scenarios use independent stores, a virtual clock and controllable links. Count actual external calls as well as recorded outcomes across restart. Tailnet runs require explicit `ORBIST_TAILNET=1` and dedicated devices. Platform rows require real operating systems, installed drivers, deployment environments or verified stores. Record versions and evidence per target. Built-in transport rows remain planned until that backend is available.

For visual checks, compare GPUI captures against the matching boards using current interaction rules. Check focus and accessible names alongside static and reduced-motion captures. Leave unresolved design choices open.
