# Edge cases by acceptance case

These are planned tests. A row describes an observable result and does not establish passing coverage. See the [product spec](../product.md), [acceptance map](../acceptance.md), [pinned inventory](../infinitary-coverage.md) and [GPUI guide](../../design/gpui-redesign/design.md).

| Case | Unit | Integration | Scenario | Tailnet | Platform | Visual | Total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [I01 · Ask, delegate and resume](i01.md) | 1 | 8 | 7 | 0 | 0 | 1 | 17 |
| [I02 · Cards, stage and keyboard](i02.md) | 0 | 5 | 4 | 0 | 0 | 7 | 16 |
| [I03 · Accounts, routing and usage](i03.md) | 1 | 9 | 9 | 0 | 1 | 1 | 21 |
| [I04 · Projects, delivery and automation](i04.md) | 0 | 7 | 8 | 0 | 0 | 1 | 16 |
| [I05 · Tools, knowledge and integrations](i05.md) | 0 | 13 | 5 | 0 | 0 | 1 | 19 |
| [I06 · Permission, consent and privacy](i06.md) | 2 | 11 | 5 | 0 | 0 | 1 | 19 |
| [I07 · Devices, phones and recovery](i07.md) | 0 | 9 | 16 | 1 | 0 | 1 | 27 |
| [I08 · Saved data and published compatibility](i08.md) | 1 | 14 | 4 | 0 | 0 | 1 | 20 |
| [I09 · Diagnostic and evaluation tools](i09.md) | 0 | 8 | 4 | 0 | 0 | 1 | 13 |
| [N01 · Native, quiet desktop](n01.md) | 0 | 6 | 7 | 0 | 0 | 8 | 21 |
| [N02 · Transparent horizontal scale over Tailscale](n02.md) | 0 | 9 | 7 | 3 | 0 | 1 | 20 |
| [N03 · Effective configuration per computer](n03.md) | 1 | 3 | 30 | 0 | 6 | 6 | 46 |
| [N04 · Projects, context and autonomy](n04.md) | 0 | 12 | 6 | 0 | 0 | 2 | 20 |
| [N05 · One active coordinator and v1 failover](n05.md) | 1 | 1 | 16 | 0 | 0 | 1 | 19 |
| [N06 · Checkpoints and effect recovery](n06.md) | 0 | 6 | 18 | 1 | 1 | 1 | 27 |
| [N07 · Capacity, quotas and routing](n07.md) | 2 | 7 | 24 | 0 | 0 | 3 | 36 |
| [N08 · Public site, installation, mobile release and auto-updates](n08.md) | 0 | 6 | 16 | 0 | 14 | 0 | 36 |
| [R01 · Delivery and reuse](r01.md) | 0 | 7 | 8 | 0 | 2 | 1 | 18 |
| [R02 · Repository checks](r02.md) | 0 | 11 | 2 | 1 | 0 | 0 | 14 |
| **Total** | 9 | 152 | 196 | 6 | 24 | 38 | 425 |

Run each listed variant independently, changing one fault or boundary at a time. For inherited cases, parameterize by the mapped inventory rows, supported platforms, versions and build channels. Compare allowed results and refusals with the pinned behavior, subject to Orbist’s explicit changes. Use synthetic accounts, secret canaries and recorded service responses.

Unit rows exercise pure rules through the named test targets. Integration rows isolate one crate. Scenarios use independent stores, a virtual clock and controllable links. Count actual external calls as well as recorded outcomes across restart. Tailnet runs require explicit `ORBIST_TAILNET=1` and dedicated devices. Platform rows require real operating systems, installed drivers, deployment environments or verified stores. Record versions and evidence per target. Built-in transport rows remain planned until that backend is available.

For visual checks, compare GPUI captures against the matching boards using current interaction rules. Check focus and accessible names alongside static and reduced-motion captures. Leave unresolved design choices open.
