# card-action

Verdict: pass
Score: 60
Desktop tree: `8fb8fb133b0acc7371fdc357952e6b4127f5d5b8`

1. Footer (board Crd-Actions required action; design.md "lead with the consequence ... then the keys"): expected "Run in Terminal" as the primary (cyan outline, Ctrl+R) with "I ran it" secondary. Actual: "I ran it" is the primary with the Enter-style outline and "Run in Terminal" is secondary; the likely action is demoted. Severity: major.
2. Header: no agent/terminal tile; chip "REQUIRED ACTION" is bare text, board has a pill. Severity: major.
3. Command box (board: "$ pnpm codesign:local" with a Copy button on the right, "Done when..." sits in the footer left): actual has a bar accent, no "$", no Copy button, and "Done when" inside the box. Severity: minor.
4. Consequence lead (board: warning icon line, then WHY YOU and TARGET label rows): actual is one sentence plus a mono "Target:" sentence in JetBrains Mono; words belong in Space Grotesk. Severity: minor.
5. "Your own answer" input on an action card is not on the board. Severity: minor.
6. Keycap "Ctrl+." for the I ran it key reads as a stray dot; board uses a command-dot glyph. Severity: minor.
