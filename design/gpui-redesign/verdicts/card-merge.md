# card-merge

Verdict: fail
Score: 42
Desktop tree: `8fb8fb133b0acc7371fdc357952e6b4127f5d5b8`

1. Risk radar (board Crd-Merge; design.md "Merge ... a risk radar"): absent. The verdict shape is not drawn. Severity: major.
2. Body (design.md: "three columns (Why, What changed, Before / After)"): actual is a single column with only "What changed" as text lines; no Why column, no change bars, no Before / After comparison. Severity: major.
3. Stats (board: FILES / LINES / CHECKS / RISK strip with hairline cells): actual is one mono sentence "Files: 6 Lines: +136 -16 ...". Severity: major.
4. After-merge strips (design.md: "the after-merge strips sit under it, ember first"): actual are disclosure rows inside the card, not separate strips, no ember outline for "you need to", and the "crew starts" strip is collapsed. Severity: major.
5. Header: no agent tile; chip reads MERGE where the board shows a Decision pill. Severity: minor.
6. Typography: phrases such as "Sign the helper on your Mac" and "12 of 12 checks passed" are set in JetBrains Mono; they are words and should use Space Grotesk. Severity: minor.
7. Footer: Discard, Keep for later (Ctrl+Shift+M), Merge (Ctrl+Enter) match the order; label should read "Merge when checks pass" per board. "Your own answer" input is not on the board. Severity: minor.
8. Pager "Card 1 of 1" with arrows is superfluous for a single card. Severity: minor.
