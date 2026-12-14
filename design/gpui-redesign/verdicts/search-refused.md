# search-refused

Verdict: pass
Score: 84
Majors: 0
Desktop tree: `e8da3cb3201cc6d8e0d3446c7634485dffa7b8da`

1. Refused command (design.md: a refused command stays visible with its reason): "Stop all crewmates" stays in the list and carries the text "Nothing is running" in ember on the right. The reason is a text cue. Severity: none.
2. Refused row styling (board: dimmed row with a square icon): the row is not dimmed and keeps the bolt icon, so it looks like an enabled row apart from the reason text. Severity: minor.
3. Selected row: the refused row is the highlighted one, with the fill raised. Enter on it does nothing visible in a still. Severity: minor.
4. Filter: query "stop" shows Commands then Settings ("Stop command", General). Grouping and mono group label match the board. Severity: none.
5. Backdrop: the empty greeting ("What should we work on first?") sits behind the panel and its heading is clipped by the panel bottom edge. Fixture state, but the overlap looks untidy. Severity: minor.
6. Footer keycaps and the Esc keycap in the input are present. Severity: none.
7. Fixture shows "Nothing is running" while the other frames show running pods; sample-data difference. Severity: minor.
