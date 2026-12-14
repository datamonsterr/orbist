# Orbist

Read [the product spec](docs/product.md) and use the [pinned Infinitary inventory](docs/infinitary-coverage.md) for parity work.
Keep capability changes in the spec and [acceptance map](docs/acceptance.md) with links to the tests and outstanding journeys.
Follow [the GPUI design](design/gpui-redesign/design.md) for UI changes. Keep the interactive preview aligned with current behavior and preserve the imported canvas as a reference.
Keep changes small and preserve existing product and saved-data behavior.

Delegate implementation through SO when available.
Load `use-so-mcp` before delegating and use `so-cli` for shell status and run inspection.
Leave harness selection on auto and respect the orchestrator's reserved accounts.

Run `scripts/check` once after the final edits.
If it fails, report the failing check and use targeted diagnostics.
Do not repeatedly run the full gate.
