# card-merge

Verdict: pass
Score: 76
Desktop tree: `d25572a7eeb0631a8026afc0bc0dbe672c8d6013`

Fixed since last verdict: risk radar, FILES / LINES / CHECKS / RISK strip with bar and dots, Why / What changed / Before-After columns, ember-outlined "After merging, you need to" strip first, agent tile, Decision pill, no pager for a single card.

1. After-merge strips (board: three separate strips - you need to, the crew starts, steps only you can do - each row with icon and right-aligned mono note, Run in Terminal action in the ember strip): actual has two strips, plain text rows without icons or notes, no third strip, and the "crew starts" strip is clipped at the tools row. Severity: major.
2. Footer (board: Discard / Keep for later / Merge when checks pass in the card footer, strips below the card): buttons sit mid-card between evidence and strips; label reads "Merge" with a Ctrl+Enter keycap. Severity: minor.
3. Radar (board: label "Blast rad", polygon clear of labels): "Blast radius" label collides with the polygon and the radar crowds the title. Severity: minor.
4. Before / After (board: drag handle circle): handle missing; labels fine. Severity: minor.
5. Extra "Review evidence" disclosure open by default; detail should rest closed (Viz board "detail on rest or open, never by default"). Severity: minor.
6. Bottom of card: tools row and Esc keycap pushed below the clipped strips; panel is very tall. Severity: minor.
