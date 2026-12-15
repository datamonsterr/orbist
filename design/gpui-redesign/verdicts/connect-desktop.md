# connect-desktop

Verdict: fail
Score: 62
Majors: 2
Desktop tree: `a0223774c87a7c4745386b4d4b823436794a3317`

Judged mainly against design.md First run ("allow command for this computer, a link field and Connect", typography rule: Space Grotesk for words, JetBrains Mono for data, keycaps on main actions) and against sibling first-run.png. The board is worker-drawn.

1. Right panel, "Copy command" and "Connect": both render as bare centred text with no border, fill or hover affordance. The board draws them as bordered full-width buttons with Connect accent-outlined and the keycap inside; first-run.png draws "Check again" as a bordered button with a keycap. The main action of the step does not read as a button. Severity: major.
2. Right panel, command text "orbist --headless request-desktop 8EFWk..." is set in Space Grotesk, small and muted. It is data (a shell command and a fingerprint) that the user must compare and copy; design.md and the board use JetBrains Mono, and the allow-desktop capture shows the same fingerprint in mono. Ambiguous characters (I, l, 1) are not distinguishable in the proportional face. Severity: major.
3. Link field: drawn as an outlined input with the placeholder "orbist://home?..." in proportional type; the board shows an empty field. Placeholder acceptable but should be mono as a link. Severity: minor.
4. Panel anatomy: heading "Connect to your other computer", instruction copy, command, Copy command, field, Connect with Enter keycap, in the board's order. Present. Alignment is centred for the buttons but left for the text, inconsistent with the left-aligned board. Severity: minor.
5. Left side: welcome, three choices with the chosen "Another computer" in accent outline and a keycap, footnote. Identical to first-run.png apart from the selection; correct. Top bar shows the tab strip and keycaps; the board's reduced bar is a stale board difference. Severity: none.
6. Tokens, hairlines, sentence case and no emoji are correct. Severity: none.
