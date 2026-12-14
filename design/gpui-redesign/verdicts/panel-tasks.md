# panel-tasks

Verdict: fail
Score: 52
Desktop tree: `8fb8fb133b0acc7371fdc357952e6b4127f5d5b8`

1. Panel header (design.md Panels: 'Counts are marks, not words'; Pan-Rails Tasks header with beacon/arc/ring/tick counts): expected the header to carry four state marks with counts. Actual: header is the word 'Tasks' with a visible 'Ctrl+Shift+F' string; counts appear only as words 'WAITING 2', 'WORKING 1' on the group lines. Severity: major.
2. Collapse (design.md: 'Every panel collapses from the chevron at its left'): expected a chevron at the left of the header. Actual: none, so collapse is not discoverable or visible as a state. Severity: major.
3. Search (design.md: Search tasks shows in the header as an icon while open, shortcut in the tooltip): actual shows the shortcut as text in the header and an always-open 'Find a task' input row. Severity: major.
4. Panel card anatomy (Pan-Rails, Pan-Anatomy): expected a rounded hairline card with the header inside and the rail sharing the board with Activity, Knowledge and Automation. Actual: a flat full-height column with no card border and only the Tasks panel. Severity: minor.
5. Rows (design.md: mark 18 px in its state style, mono key, truncated title): marks and mono keys correct, with ember working, lava waiting-failed and cyan done tick; working mark lacks the arc, queued lacks the dashed ring in the left list, and groups are named 'Waiting' not 'Waiting on you', 'Done' not 'Done · 7d'. Held/checking icon absent (sample data). Severity: minor.
6. Placement: the Tasks panel opens on the left; the board puts Tasks on the right rail. design.md does not pin a side, but the right strip still shows the same marks, so state reads without colour. Tokens, fonts, hairlines match; no emoji. Severity: minor.
