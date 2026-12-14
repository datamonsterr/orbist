# card-attention-error

Verdict: fail
Score: 62
Majors: 1
Desktop tree: `e8da3cb3201cc6d8e0d3446c7634485dffa7b8da`

1. Figure (Crd-Attention error board): board draws a dark mono log box ("$ turn 14 · provider reply", lava "x 503 service unavailable", "the provider asked to try again later") then a shield line "Nothing was lost. The task keeps its place." App shows a bordered "Provider reply" box with two plain text rows ("turn 14: 503 service unavailable" with a lava rule, "Request: Authorization: ••••" with a grey rule); no mono log, no "$" or "x" mark, and the second row is not in the board. Severity: major.
2. Footer (board: Discard left, Retry with arrow icon right): Discard is missing; the button reads "Try again", no icon. Severity: major.
3. Reassurance line (board: shield icon, placed under the log): sits at the top without the icon. Severity: minor.
4. Reply row copy ("Reply to your first mate..." on board vs "Your own answer"). Severity: minor.
5. Stack chrome wraps the card. Severity: minor.
6. The lava rule on the first row is backed by the words "503 service unavailable"; no colour-only state. No defect.
