# card-guide

Verdict: pass
Score: 70
Desktop tree: `d25572a7eeb0631a8026afc0bc0dbe672c8d6013`

Fixed since last verdict: agent tile in head, filled Guide pill, "Question 1 of 3" lead, keycaps for options and Send answers, tools row on one line.

1. Question stepper (board Crd-Guides: numbered rows, status line "Not answered" or the answer, current row a filled bordered tile, footer "Question n of m" with prev/next beside the forward button): actual is still a plain "Questions" list with a thin side tick, rows read "Platforms, now / Release window, waiting", no numbers, no filled current row, no prev/next. Severity: major.
2. Chip (design.md derived chips: Decision, Note, Attention, Ended, Task, Past): reads "Guide", not a listed kind; board uses Decision. Severity: minor.
3. Bands (board: hairline-divided bands, forward button in footer bar bottom-right): no dividers; Send answers floats above the tool row. Severity: minor.
4. Esc keycap sits alone on its own line under the tools row. Severity: minor.
5. Options row duplicates the stepper question list; the board shows only the stepper for the current question. Severity: minor.
