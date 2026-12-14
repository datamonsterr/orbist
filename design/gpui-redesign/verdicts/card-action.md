# card-action

Verdict: pass
Score: 66
Desktop tree: `d25572a7eeb0631a8026afc0bc0dbe672c8d6013`

Fixed since last verdict: agent tile, filled Required action pill, command in a code box, keycaps on both buttons.

1. Lead (board Crd-Actions: warning-icon line "FM3K-115 waits on this step.", then WHY YOU and TARGET label rows, only "orbist" in mono): actual is one running sentence with no icon or label rows, and the "Target" value "this computer, in the folder orbist" is entirely JetBrains Mono (words belong in Space Grotesk). Severity: major.
2. Primary action (board: Run in Terminal on Cmd+R is the filled primary at right, I ran it secondary left): actual makes "I ran it" the primary and Run in Terminal secondary, reversing the fix-on-Enter rule in design.md "Cards and notes". Severity: major.
3. Command box (board: "$" prompt and Copy button): neither present; a cyan accent bar replaces them. Severity: minor.
4. Pill and tile colour (board: cyan terminal tile and cyan pill): ember warning tile and ember pill. Defensible as needs-you, but differs from board. Severity: minor.
5. "Done when ..." line (board: footer left): sits inside the command box. Severity: minor.
6. "Your own answer" row is not on the board. Severity: minor.
