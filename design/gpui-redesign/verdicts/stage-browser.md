# stage-browser

Verdict: pass
Score: 82
Majors: 0
Desktop tree: `08c06d827aa9f103f38ed439b2fda88eed2c1320`

No blockers or majors. One chrome row (back, forward, reload, address with "Not secure", Take control, Stop browser), skeleton page with highlighted target card and crewmate pointer chip, Back to the card on Esc with status line.
1. Chrome row (board: icons on Take control and Stop browser, Cmd+L keycap in the address, overflow button, path in address): text-only buttons, no keycap, no overflow, host only. Severity: minor.
2. Tab (board: "Browser · localhost:5173"): reads "Browser 7". Severity: minor.
3. Page body (board: app frame with top bar and sidebar, glowing target card with a button): simpler skeleton; pointer chip lacks the pointer glyph. Severity: minor.
4. Footer (board: back chevron and an ember state dot before the status): both absent. Severity: minor.
5. Header pill truncated as in stage-record. Severity: minor.
