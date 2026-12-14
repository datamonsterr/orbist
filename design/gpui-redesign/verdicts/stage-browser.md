# stage-browser

Verdict: pass
Score: 80
Majors: 0
Desktop tree: `47946e98ab7613453e45e77fec24fd1c52f512ce`

No blockers or majors. One chrome row (back, forward, reload, address with "Not secure", Take control, Stop browser), skeleton page with highlighted target card and crewmate pointer chip, Back to the card on Esc with a status line.
1. Chrome row (board: icons on Take control and Stop browser, Cmd+L keycap in the address, overflow button, path in the address): text-only buttons, no keycap, no overflow, host only. Severity: minor.
2. Tab (board: "Browser · localhost:5173"): reads "Browser 7". Severity: minor.
3. Page body (board: app frame with top bar and sidebar, glowing card with a button): simpler skeleton; pointer chip lacks the pointer glyph and sits inside the card. Severity: minor.
4. Footer (board: back chevron and ember dot before the status): both absent. Severity: minor.
5. Header pill truncated as in stage-record. Severity: minor.
