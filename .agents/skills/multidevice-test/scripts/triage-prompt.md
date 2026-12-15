# Failure Triage Prompt (Agent Judgment)

Fill one entry per failing journey in `state/rounds/<ts>/round.json` under `"findings"`.
Do NOT create findings for `infra_error`, `blocked`, `not-implemented`, or `stale` steps
(log those in `NOTES.md` or report as round-level status instead).
Exception — If triage confirms a product bug behind an infra failure, set `"failure_class": "product"` on the finding to file it.

## Instructions

1. Read the failing step's `command`, `stdout`, `stderr`, and collected logs under
   `state/rounds/<ts>/evidence/<host>/<step_id>/`.
2. Inspect the target checkout (`round.json` -> `source_dir`) to identify the exact
   root cause with `file:line` citations.
3. Check `docs/product.md` and `docs/acceptance.md` for the relevant case ID.
   - If the product spec is ambiguous or two reasonable behaviors conflict, set
     `"needs_decision": true` and do NOT dispatch a fix agent.
4. Scrub any secret, token, or canary value before writing `evidence`.
5. Append the JSON object below to `round.json` -> `"findings"`:

```json
{
  "kind": "bug",
  "case": "N02",
  "journey_id": "J03",
  "title": "Short imperative summary of the defect",
  "what_was_tested": "Step and topology exercised (tier, coordinator, fault injected).",
  "repro": "Exact deterministic command sequence or run-round --only invocation.",
  "evidence": [
    "Key redacted log line 1",
    "Key redacted log line 2"
  ],
  "root_cause": "crates/<crate>/src/<file>.rs:<line> — concise explanation of why it failed.",
  "proposed_fix": "Smallest change to fix the defect while preserving existing behavior.",
  "verify": "Exact unit test + `scripts/run-round --only <JID>` check to confirm the fix.",
  "needs_decision": false
}
```
