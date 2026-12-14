# search-open

Verdict: pass
Score: 72

1. List groups (design.md "Command search": one grouped list of commands, cards, settings, tasks): Tasks group is missing; app shows Commands, Cards, Settings only. Severity: major.
2. Row icons (board): each row has a leading icon (task board, knowledge, mark, setting glyphs). Actual: text only. Severity: minor.
3. Input row (board): leading search glyph, caret, Esc keycap. Actual: no glyph or caret; Esc keycap present. Severity: minor.
4. Refused command (design.md: refused command stays visible with its reason; board "Stop all crewmates ... Nothing is running" in ember, dimmed): app shows "Stop all crewmates" enabled with no reason. Acceptable if crew is running (it is in the fixture), so no defect. Severity: minor (none).
5. Footer: "move / open / close" keycaps match; board's right-aligned "Click a row to select it" hint is absent (known gap). Severity: minor.
6. List length: Settings group overflows and a final row is clipped under the footer divider (y~1300), while the board fits rows without clipping. Severity: minor.
7. Panel size: app panel is wider and taller (x 572-1846, y 162-1370) than the board (x 656-1762, y 176-1248). Severity: minor.
8. Matches: first row highlighted, mono keycaps and mono task keys at right, uppercase group labels in muted grey, void scrim, hairline border. Sample data differs (ORB vs FM3K), not a defect.
