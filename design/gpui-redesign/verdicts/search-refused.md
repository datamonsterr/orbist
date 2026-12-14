# search-refused

Verdict: pass
Score: 89
Majors: 0
Desktop tree: `683f48f58ecf720cf22ec82f8bba6c01047cf18b`

1. Refused command (design.md Command search: a refused command stays visible with its reason): "Stop all crewmates" stays listed, dimmed with a square icon, and carries "Nothing is running" in ember on the right. Matches the board. Severity: none.
2. Selected state (board: refused row not selected): the refused row holds the raised fill, so it reads as the active row. Enter does nothing, which is acceptable; selection could skip refused rows. Severity: minor.
3. Filtered list: query "stop" shows Commands then Settings ("Stop command", General); grouping and mono group label match. Severity: none.
4. Backdrop: greeting heading sits directly under the panel bottom edge and looks clipped; board backdrop is empty void. Severity: minor.
5. Input: query text, caret and Esc keycap present; footer keycaps present. Severity: none.
6. Chrome differs from the board (tabs, rails, keycaps in top bar); design.md main screen. Severity: none.
