# System 1 decision goldens

Four synthetic requests paraphrase recent Orbist planning, canvas, CI and
token-saving sessions. Each request goes separately to TypeSafe Jev 1.14.0
and Cloudflare Workers AI Clef Flash. Both must match all three labels for
every case. A 50% edit-intent score is inconclusive and fails. This label
tests interpretation only. It grants no permission to edit.

[Questions](questions.json) define the evaluation instructions and answer
structure. Only the task and questions reach either model. Keep real transcripts,
credentials and expected answers out of those fields. The runner sends at most
eight requests per run, with no retries, fallback or model judge. Either
provider may bill usage.

From the repository root, run the offline checks with
`python3 -B -m unittest discover -s evals/system1`. For a live replay, export
`TYPESAFE_API_KEY`, `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` in a
trusted shell, then run `python3 -I evals/system1/run.py --live`. Prefer a
dedicated token scoped to Workers AI on the evaluation account. Keep secrets
out of worktree copies.

[GitHub Actions](../../.github/workflows/system1-goldens.yml) uses the
main-only `system1-goldens` environment. Live evaluation runs on pushes to
main touching the cases, questions, runner or listed System 1 contract and
provider paths. PRs have no live step. Path filters operate at file granularity.

This is a provider baseline for [N07](../../docs/product.md#n07). The runner
calls the providers directly. Changes in watched Rust files rerun the baseline
but do not change the request unless reflected in the evaluation inputs.
Sharing the production request builder and verifying actual hook routing,
disclosure checks, fallback and spend remain integration work.
