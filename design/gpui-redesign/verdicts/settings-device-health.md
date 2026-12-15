# settings-device-health

Verdict: pass
Score: 88
Majors: 0
Desktop tree: `7f2eb7b83925c7db617b356bc8d1b1fde33fc0ea`

Judged against Set-DeviceHealth and design.md "Machines and agent settings", on the capture with host-sampled readings. Anatomy matches the board: cyan breadcrumb with Esc, device title, subtitle, HEALTH, POWER · OFF BY DEFAULT and HISTORY cards, mono data on the right, hairline rows, void background, no emoji.

1. Health card, Available (top of card): board reads "Balanced · plugged in". Capture reads "No adjustment recommended · external power", the projected host reading. The agents and builds counts stay in mono at the right. Sample and projected data, not a defect.
2. Health card, Memory and Configuration applied: "8 GB free", "8 / 16 GB used", "Matches the workspace template." and "rev 12" all match the board, with monitor and check icons. No mismatch.
3. Power card: Smart wake and Smart sleep are stacked with icons, both toggles off, copy names studio-mac. Smart sleep uses a power icon where the board uses a moon. Minor.
4. History label: reads "HISTORY" where the board reads "HISTORY · TODAY". Minor.
5. History rows: "Build finished" uses a clock icon where the board uses a history icon, and the underlined "Moonrise / Star chart" link is an intentional interaction affordance. The setup row reads "Machine setup / Environment agent · 3 of 5 steps" with a terminal icon, where the board has "Machine setup complete · 5 of 5" with a check. This is in-progress sample data. "Open session" keeps its Enter keycap. Minor.
6. Frame top (additional chrome): the capture shows an app-level "Settings" bar with its own Esc keycap above the page, and the page then repeats a "Settings / Devices" breadcrumb with a second Esc. The board shows only the breadcrumb. The duplicate Esc keycap is redundant, but the back action is still readable. Minor.
7. Layout: the capture is laid out at the 880 px state width with 24 px side margins where the board has a wider inset. Spacing only. Minor.
8. Typography and tokens: Space Grotesk for words, JetBrains Mono only for data, sentence case, ice-cyan breadcrumb and hairlines hold. No mismatch.
