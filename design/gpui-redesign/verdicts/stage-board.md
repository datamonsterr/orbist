# stage-board

Verdict: fail
Score: 38
Desktop tree: `8fb8fb133b0acc7371fdc357952e6b4127f5d5b8`

1. Whole view (design.md "Stage views and functions", Task board: each tile is the crewmate's pod, size = complexity, ring = state, with key, title and one word; Waiting on you sits on top; board Stg-Board): app shows plain rows with a small mark, key and title. No pod rings, no size scaling, no one-word state. Severity: blocker.
2. Waiting on you (board: highlighted band above the columns with Show all and W keycap): app makes Waiting just a first column, nothing sits on top. Severity: major.
3. Header and controls (board: count, project chips, tag chips, Board/Backlog/Done/By tag switch, Find with "/" keycap, close, pager, Dropped): none present. Only "Tasks" and an Esc keycap. Severity: major.
4. Working and queued columns lose the state marks (spinning arc, dashed ring) that carry state without colour. Colour dots exist only in the right rail. Severity: major.
5. Frame (board: raised hairline overlay panel over a dimmed stage): app fills the stage with no panel; most of the screen is empty void. Severity: minor.
6. Matches: Space Grotesk titles, JetBrains Mono keys and column labels, uppercase sentence-case labels, Esc keycap, tokens and chrome per main-rest (tabs win over board project pill).
