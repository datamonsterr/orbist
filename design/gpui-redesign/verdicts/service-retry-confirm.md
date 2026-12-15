# service-retry-confirm

Verdict: pass
Score: 90
Majors: 0
Desktop tree: `c0b30f84094f8c1d06e226fe1b3c3b8a2a1d366e`

1. Confirmation card, bottom right, x 1297-2297, y 1331-1437 (design.md "Confirmation": asks in the place it was pressed, one sentence naming what pauses, the action that goes ahead and the one that keeps things as they are): card sits in the same notice strip as the tailnet notice, ember text, hairline border, canvas unblocked. Matches.
2. Sentence (design.md): "Retrying restarts the service and pauses this work until it is back: payments-api, release-notes" matches the specified wording and names the running work. No defect.
3. Actions: "Pause and retry" with an Alt+R keycap, then "Keep running". Matches design.md (Pause and retry carries Alt+R; Keep running has none). Order and wording are correct. No defect.
4. Card width and wrapping: card widens to fit the single-line sentence and anchors to the right edge; the actions row is on its own line. Board has the same structure. Minor: the sentence runs nearly edge to edge of the card, with tight right padding (about 18 px).
5. Keep running has no cue beyond ember text and no dismiss key (such as Esc); nothing in design.md requires one. Minor.
6. Chrome consistency with main-rest.png: top bar, rails, input pill and status bar are identical. No defect.
