# card-preview

Verdict: fail
Score: 40
Desktop tree: `8fb8fb133b0acc7371fdc357952e6b4127f5d5b8`

1. Figure (design.md Cards and notes: 'a working preview makes its figure playable'; Crd-Kinds working preview): expected a live body (the card that drops), a stepped slider with the current value (1.8s) between Calm and Snappy, and a Revised tag. Actual: a 'Working preview' box holding two text segments 'Calm | Snappy'; no body, no slider, no value, nothing to play. The decision cannot be previewed. Severity: blocker.
2. Card head: no agent pod. Severity: major.
3. Primary action: 'Use this speed' does not state the value; board reads 'Keep 1.8s' with Ask more on Ctrl+2 left. Ask more keycap is present, which matches. Severity: minor.
4. Disclosures 'Checks', 'Failed check log', 'Review evidence' appear on a speed-tuning preview, adding noise and a failure-flavoured row with no failure; they are collapsed, so detail is not default. Severity: minor.
5. Chip is bare uppercase 'DECISION'; 'Your own answer' field is not in the board for a preview. Severity: minor.
6. Tokens/type/keycaps otherwise match; no emoji. Positive.
