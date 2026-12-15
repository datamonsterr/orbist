# service-notice

Verdict: pass
Score: 92
Majors: 0
Desktop tree: `58c8eee459c60b7568ba3b7247f2477a7559694c`

1. Notice strip, bottom right, x 1434-2297, y 1331-1437 (design.md "Service notice": notice strip above the status bar at the right, in ember, never blocks the window): card is right-aligned above the status bar, ember text on a hairline-bordered surface, scene fully visible. Matches. No defect.
2. Words (design.md tailnet fallback row): "Could not join your tailnet: tailscale is logged out. Running on this computer only." then Retry. Exact copy, sentence case, Space Grotesk, no emoji. No defect.
3. Retry action (design.md "Keyboard first" and "Confirmation": Retry carries the Alt+R keycap): Retry now shows an Alt+R keycap in JetBrains Mono with a hairline border, consistent with the top-bar keycaps. Fixes the previous missing-keycap mismatch. No defect.
4. Card height and spacing: card is about 8 px taller in the capture (1331-1437) than the board (1345-1437) and the gap between the message and Retry is slightly looser. Minor.
5. Retry is still plain ember text with no underline or button chrome; the keycap makes it readable as an action without colour. Minor.
6. Chrome consistency with main-rest.png: tab bar, keycaps, rails, input pill and status bar are identical. Board window chrome and sample agents differ, which is allowed. No defect.
