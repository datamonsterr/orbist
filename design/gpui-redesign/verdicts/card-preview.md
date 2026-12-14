# card-preview

Verdict: pass
Score: 80
Majors: 0
Desktop tree: `683f48f58ecf720cf22ec82f8bba6c01047cf18b`

1. Pod mark, ember "Revised" tag with reason, live body box with stacked back card, five-step slider with filled dots, track line and open dots with "1.8s", Keep 1.8s on Ctrl+Enter, Ask more on Ctrl+2. Matches Crd-Kinds working preview. Severity: none.
2. Disclosures "Checks", "Failed check log", "Review evidence" appear on a preview with no failure; design.md Notes says detail is never shown by default, and a "Failed check log" row with nothing failed is misleading (kept for existing tests). Collapsed, so not a blocker. Severity: minor.
3. Actions: board has Ask more left and Keep right in one bar directly under the slider; app puts a reply row and three disclosures between slider and the action bar. Severity: minor.
4. Reply row "Reply to your first mate..." is not on the board for a preview. "1.8s" label sits centred under the middle dot; slider ends at the dots rather than spanning the box. Severity: minor.
5. Body box sits inside an extra bordered "Working preview" frame with a caption; the board has the body alone. Severity: minor.
