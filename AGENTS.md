# Orbist

Read [the product spec](docs/product.md) and refer to [Infinitary](https://github.com/infinitary-labs/infinitary-apps) for inherited behavior.
Keep capability changes in the spec and [acceptance map](docs/acceptance.md) with links to the tests and outstanding journeys.
Follow [the GPUI design](design/gpui-redesign/design.md) for UI changes. Keep the interactive preview aligned with current behavior and preserve the imported canvas as a reference.
Keep changes small and preserve existing product and saved-data behavior.
Follow [debug trace coverage](docs/development.md#debug-trace-coverage) for runtime Rust changes.

Delegate implementation through SO when available.
Load `use-so-mcp` before delegating and use `so-cli` for shell status and run inspection.
Leave harness selection on auto and respect the orchestrator's reserved accounts.

Follow the [handoff workflow](docs/development.md#instruction-to-merge). The coordinator records the first implementation instruction in UTC, syncs main before fanout and before opening the PR, and owns integration.
SO agents run affected tests only. The coordinator runs `heavy scripts/check --quick` locally (omit `heavy` where unavailable) before costly integration and `CHECK_BASE=origin/main scripts/check --local` once on the final integrated edits. The full command takes the repository lock before invoking `heavy` when available.
If it fails, report the failing check and use targeted diagnostics.
Do not repeatedly run the full gate.
Report ready PRs and CI blockers promptly. Merge only with explicit authorization and all required checks passing on the reviewed head. Never bypass checks.
