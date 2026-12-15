# settings-usage

Verdict: pass
Score: 87
Majors: 0
Desktop tree: `c0b30f84094f8c1d06e226fe1b3c3b8a2a1d366e`

Previous verdict items rechecked: 1 (Work dropdown and Wrapped on own row) persists, minor. 2 (stray "Affected" card) is gone; the frame now ends mid-row in Recent tasks, see 2. 3 (daily bars short) is fixed: bars fill the card to the baseline with an accent latest bar. 4 (per-model spacing) persists, minor. 5 (state shapes) is fixed in part, see 5.

1. Filters row (board Set-Usage: Show usage as, Period, "Work: All" and Wrapped right-aligned on one row): Work is a labelled dropdown with chevron and Wrapped wraps to its own left-aligned row under it, pushing everything down about 80px. Minor.
2. Bottom of frame (board Recent tasks: five rows then See more): frame cuts at the third row (FM3K-097), so rows 4 and 5 and See more are not visible. Caused by the taller layout in 1 and 4; the layout needs about 150px more height at 1560. Minor.
3. Recent tasks status dots (board: grey dots, ember for stalled, lava for error): first two rows use cyan dots, FM3K-097 uses a red X. Shapes keep state readable without colour (good), but cyan on ordinary rows spends the accent on non-primary data. Minor.
4. Tokens per model (board: value column right-aligned, bars long): model names are centred in their column rather than left-aligned, and the value column sits further from the card edge. Minor.
5. Daily usage (board: bars up to 3/4 of card height, Dec 14 and 394k header): matches; bars are slightly more uniform in height. Minor.
6. System 1 savings strip (design.md Usage row): present, see settings-usage-savings for detail.
7. Matches: three readouts in mono, Wrapped accent button with star, Where it went stacked bar with cyan segment and legend percentages, four detail readouts with Input in cyan, Sort control, Space Grotesk for words, JetBrains Mono for data, sentence case, no emoji, hairline cards on void.
