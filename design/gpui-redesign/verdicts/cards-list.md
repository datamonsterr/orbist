# cards-list

Verdict: fail
Score: 50
Desktop tree: `8fb8fb133b0acc7371fdc357952e6b4127f5d5b8`

1. List rows (board Stg-Stack List column): expected rows with a kind icon tile, title, and a right-aligned id or age in mono (FM3K-120, now, 12m). Actual: title plus a Title-case kind label only; no icon tiles, no ids or ages. Severity: major.
2. List header (board: "Put every card aside" with shift-X keycap beside the switch): absent. Severity: major.
3. Footer of list (board: "Put aside . 3" fold row): absent. Severity: major.
4. Body (board: list only, the selected row highlighted): app appends the full Decision card (options, own answer, buttons, tools, pager) under three rows, so the list is not a list view and the card repeats its tools. Severity: major.
5. Kind labels use mono Title case while the card chip is uppercase; inconsistent chip style. Severity: minor.
6. Attention row uses lava text, readable without colour only through the word. Acceptable. Severity: minor.
7. Same header gaps as stack-open: no agent tile in the embedded card, tools without size steps, duplicate Ctrl+Shift+M. Severity: minor.
