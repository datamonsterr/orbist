# Development

## Prerequisites

- Git checkout, Bash, Python 3, and Rust via `rustup`. [`rust-toolchain.toml`](../rust-toolchain.toml) pins Rust 1.100.0 with rustfmt and Clippy; use [`Cargo.lock`](../Cargo.lock) and `--locked` for reproducible Cargo commands.
- Linux GPUI builds need a C toolchain, `pkg-config`, and native X11/Wayland, keyboard and font libraries (for Debian-family systems: `build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libfontconfig1-dev libfreetype-dev`). These names follow the cached GPUI 0.3.0/Sorcar stack; use distro equivalents elsewhere. The current workspace has no desktop binary, so this is a build prerequisite, not a runnable app check.
- Node 24 and npm are only needed to re-record parity against the pinned Infinitary checkout. Committed examples replay offline. Chromium is useful for the standalone design preview and browser checks; it does not exercise the native GPUI journey.
- GitHub work needs Git remote access and `gh auth status` should show the intended account. Orca workspace access and SO credentials are separate. Leave SO harness routing automatic; never pin a coordinator account reserved by the orchestrator. Keep coordinator-local Cargo state and `.env` under coordinator control, and leave hook invocation to the coordinator.

## Local checks and limits

The coordinator runs `scripts/check` once after edits. Focused checks include `cargo test --locked --workspace` and `cargo test --offline --locked -p orbist-domain --test split_task_key_oracle_replay`. For parity recording, set `INFINITARY_DIR` to a local checkout at the revision in [`infinitary.lock`](../parity/infinitary.lock) and run `scripts/record-parity --check`.

The acceptance map links evidence and required journeys for all 18 IDs. Cargo tests and fixtures provide model-level evidence for I01, I03–I04, I06, I08, N01–N07; R01 has committed replay and optional Node-based re-recording; R02 is the repository gate. I02, I05, I07 and I09 currently have design/reference evidence. These are realistic local checks, not proof that any required end-to-end journey passes. The remaining journey gaps are exactly those listed in [`acceptance.md`](acceptance.md): native UI and accessibility (I02), provider/repository behavior (I03–I04), MCP/browser isolation (I05), adapter revocation (I06), device/home recovery (I07–I08), diagnostics (I09), multi-project persistence (N01), real worker enrollment (N02), offline permission changes (N03), project workflows (N04), coordinator failover (N05), effect recovery (N06), measured resource limits (N07), authorized adapter launch (R01), and gate failure reporting (R02).

## Disposable remote testing

Use disposable machines, accounts, repositories and synthetic data for Tailscale and SSH journeys. Verify peer identity and explicit SSH authorization; scope enrollment credentials to one device and role, expire them, and never reuse them. Keep secrets out of Git, fixtures, transcripts and shared worker environments. Do not put credentials in tracked files; `.env` remains coordinator-local. No real host addresses belong in docs or test output.

The host manages cleanup with `disk-clean.timer` (merged clean SO and idle targets) and `cargo-target-prune.timer`. The coordinator handles local Cargo targets and `.env`; do not invoke cleanup hooks from a worker.

## Platform gaps

This repository currently provides Rust libraries, fixtures and a browser design reference, not the desktop, network transport, configuration sync, or agent execution. Native GPUI interaction, phone flows, remote worker behavior, packaging and cross-platform parity remain unverified; track their acceptance journeys rather than presenting the preview or library tests as completed product behavior.
