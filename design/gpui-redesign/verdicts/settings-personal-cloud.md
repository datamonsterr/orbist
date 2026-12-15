# settings-personal-cloud

Verdict: pass
Score: 84
Majors: 0
Desktop tree: `74bf055e02a284a03d15cac90a95b71d6515d61f`

1. Destination row (Storage card, row 2): expected a clear destination for the chosen primary shown before enabling sync (design.md Personal cloud; board shows primary, encrypted sync and what syncs). Actual: the destination is present ("Orbist account / GitHub") and the sync scope is listed, but "Studio" sits in JetBrains Mono mid-row as an orphan label with no meaning, and the label/value columns are misaligned. Minor.
2. Limits card, Workspaces/Computers/Phones: expected three aligned rows with icons and totals against 3, 10, 2 (board). Actual: totals and limits are correct (1/3, 4/10, 2/2) with chevrons to lists and "Phones at capacity" explaining the full resource, but the three cells are laid out as a row with uneven baselines, the Computers cell has no caption and the row icons are missing. Minor.
3. Recovery card: expected last confirmed copy, a Review recovery action with keycap, and a retry with its reason (design.md). Actual: "Last confirmed copy #1842 · 14:32", "Review recovery" with Enter keycap, "Sync paused / Offline · 1 pending" and "Retry sync" are all present. The destination and workspace name are not on the copy line. Minor.
4. Stalled state cue: the "Sync paused" title has no ember tone or icon, so the stalled state reads only as text. Minor.
5. Row icons (cloud, lock, sliders, history) from the board are absent throughout. Minor.
6. Back link reads "Devices" with a chevron, not the board's accent "Settings / Devices" breadcrumb. Acceptable inside the Settings chrome. Minor.
7. Local, Orbist Managed, Cloudflare and Docker are one segmented choice with the selected state visible by fill. Local-as-default is not visible because Managed is the sample. Not a defect.
