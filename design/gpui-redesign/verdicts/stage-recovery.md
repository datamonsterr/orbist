# stage-recovery

Verdict: pass
Score: 84
Majors: 0
Desktop tree: `7f2eb7b83925c7db617b356bc8d1b1fde33fc0ea`

1. Info grid (Stg-Record board, 3-column icon-and-fact grid; design.md "Stage views and functions": latest checkpoint, capture lag, missed targets and any checkpoint used to resume): all four recovery facts are present as Last checkpoint, Capture lag, Missed targets and Restored from, each with an icon, small caps label and value. Labels are readable and the anatomy matches the board. Severity: none.
2. Typography (design.md: Space Grotesk for words, JetBrains Mono only for data): values are mono (UTC timestamps, "12 s", "1", branch, "Codex"), labels, title, tabs, plan steps and the description are Space Grotesk, sentence case, no emoji. The board also sets values in mono. Severity: none.
3. Grid bottom row (board grid fills every cell): the fifth row holds only Restored from, leaving a dark empty two-thirds cell inside the grid frame with a rounded corner floating at the right. It reads as a missing cell rather than intentional space. Severity: minor.
4. Tags cell (Stg-Record board shows tags as outlined chips): shows plain mono text "infra" instead of a chip. Severity: minor.
5. Plan track (board): step ticks use check marks and an ember dot instead of the board's filled and ring dots. State is still readable without colour (check, dot, hollow ring). Severity: minor.
6. Header status pill (board shows a short reason): "Working  Replaying acknowledged requests and..." is truncated with an ellipsis, and the full text repeats in the description below. Severity: minor.
7. Chrome and tokens: Global / Orbist / Fieldnotes tabs with Ctrl+Tab replace the focus pill per design.md Top bar. Void background, ice-cyan active tab and primary keycap, ember Working state, hairline grid borders and keycaps on Open card (Enter) are correct. Board frame differs only in sample data. Severity: none.
8. Grid density (board rows are taller): rows are slightly tighter than the board's, but the text is not cramped. Severity: minor.
