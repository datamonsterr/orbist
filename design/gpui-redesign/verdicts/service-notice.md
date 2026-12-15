# service-notice

Verdict: pass
Score: 86
Majors: 0
Desktop tree: `5a008be4e549822b8b88b79a8f856252461ee86f`

1. Notice strip, bottom right (design.md "Service notice": notice sits in the strip above the status bar at the right, in ember, never blocks the window): the card sits right-aligned above the status bar, ember text on a hairline-bordered surface, and the scene behind it is fully visible. Matches the design and the board. No defect.
2. Words (design.md tailnet fallback row): "Could not join your tailnet: tailscale is logged out. Running on this computer only." followed by Retry. Matches exactly, sentence case, Space Grotesk, no emoji. No defect.
3. Retry action, second line of the card: design.md "Keyboard first" says main actions show keycaps. Retry is plain ember text with no keycap and no button or underline cue, so it is hard to tell it is pressable and shows no key. The board has the same gap. Minor.
4. Card height and spacing, x 1427-2297, y 1318-1437: the card is about 13 px taller than the board (1331-1437) and the gap between the message and Retry is looser. The board packs the lines tighter. Minor.
5. Retry-with-running-work confirmation (design.md "Confirmation": one sentence naming what pauses, Pause and retry, Keep running): not shown in this capture, which has no work running and so correctly shows none. The sibling states do not cover it. Minor coverage note, not a defect in this state.
6. Chrome consistency against main-rest.png: tab bar, keycaps, left and right rails, input pill and status bar are identical to main-rest. The board's old window chrome, sample agents and right-rail dots differ, but the design allows that. No defect.
