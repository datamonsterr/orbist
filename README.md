<p align="center">
  <a href="#what-is-orbist">
    <img src="./site/public/favicon.svg" width="80" height="80" alt="Orbist logo" />
  </a>
</p>

<h1 align="center">Orbist</h1>

<p align="center">
  Lead your coding agents like a good boss—never micromanage them.
</p>

<p align="center">
  <a href="#what-is-orbist"><strong>What is Orbist</strong></a> ·
  <a href="#prerequisites">Prerequisites</a> ·
  <a href="#installation">Install</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="./docs/product.md">Spec</a> ·
  <a href="./docs/development.md">Develop</a>
</p>

> **Early access.** The first stable release, [v0.1.0](https://github.com/orbister/orbist/releases/tag/v0.1.0), and daily nightlies ship desktop and headless builds for macOS, Linux and Windows. See [the site](https://orbister.github.io/orbist/). Builds are unsigned for now; App Store / Google Play listings are pending.

## Table of Contents

- [What is Orbist?](#what-is-orbist)
- [Why Orbist](#why-orbist)
- [Prerequisites](#prerequisites)
- [Installation](#installation)
  - [Build from source (available now)](#build-from-source-available-now)
  - [Install a release](#install-a-release)
  - [Mobile sample (iOS & Android)](#mobile-sample-ios--android)
- [Quick Start](#quick-start)
  - [Desktop and headless service](#desktop-and-headless-service)
  - [Debug a run](#debug-a-run)
- [Where Decisions Live](#where-decisions-live)
- [Develop & Verify](#develop--verify)
- [Documentation](#documentation)
- [Reference Revisions](#reference-revisions)
- [Delivery & Notices](#delivery--notices)

## What is Orbist?

Orbist is a Rust and GPUI control plane for solo builders running parallel coding agents across harnesses, accounts, and machines.

Give **Global** (for cross-project briefings) or a project's **first mate** a goal. Crewmates execute in isolated working copies while routine progress stays on the board. Decisions, approvals, and risks come back to you as focused cards—so you manage outcomes, not transcripts.

## Why Orbist

- **Be a good boss, never a micromanager.** Set direction once and let first mates split tasks across isolated worktrees. Routine retries and placement stay out of your way; only real decisions and blockers surface as keyboard-navigable cards.
- **Many harnesses, many accounts, zero self-selection.** Drive Codex (`codex app-server`), Claude Code, Antigravity (`agy acp`), and Pi (Grok, Kimi Code, Copilot, OpenCode Go, OpenRouter, Bedrock) through isolated per-account directories. `Auto` spreads load deterministically across quota windows, headroom, and machine capacity—burning zero tokens on routing—or `Pin` any session in place.
- **Scale endlessly, effortlessly.** Pair trusted desktops, headless Linux/macOS workers, and standbys over LAN, SSH, Tailscale, or an encrypted relay using single-use offers. Put the coordinator on an always-on machine, close your laptop, and pick up right where the crew left off.
- **Your phones stay in the loop.** Native SwiftUI (iOS 18+) and Kotlin/Compose (Android 10+) apps act as remote views for reviewing cards, answering questions, and annotating notes—never executing agent work themselves.
- **Exact consent and crash recovery.** Every external action passes through an exact-operation approval gate. Adaptive checkpoints, per-account secret custody, and durable effect journals keep interrupted runs recoverable without duplicate side effects.
- **Native and lean.** Built in Rust and GPUI for low-overhead desktop rendering, with a single `orbist` binary (`orbist --headless` for servers).

## Prerequisites

Desktop dictation needs FFmpeg on PATH with PulseAudio (Linux), AVFoundation (macOS) or DirectShow (Windows, set ORBIST_MICROPHONE to the input device name). In Settings → General → Dictation, enter an HTTPS or loopback base URL including the API prefix, model and optional key. Verify saves the provider locally. Choose Record to cloud for up to five minutes and use Stop to append the transcript without submitting.

### Building from source

- **Rust toolchain** pinned in [`rust-toolchain.toml`](./rust-toolchain.toml) (`1.100.0` with `clippy` and `rustfmt`) via `rustup`
- **Git**, **Bash**, and **Python 3**
- **Linux desktop build libraries** (Ubuntu / Debian):
  ```sh
  sudo apt-get install --yes build-essential pkg-config \
    libfontconfig-dev libfreetype-dev libwayland-dev \
    libx11-xcb-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
  ```

### Running agents & optional tools

- **Agent harnesses** installed and authenticated as needed: Antigravity (`agy`), Codex, Claude Code, or Pi
- **Installer runtime**: Homebrew on macOS, `curl`, `tar`, `awk`, and `sha256sum` or `shasum` on Linux/WSL; PowerShell 5.1+ on Windows
- **Optional**:
  - **Chromium** for [`design/gpui-redesign/orbist.html`](./design/gpui-redesign/orbist.html) and `cargo xtask snapshot`
  - **Node 24** for mobile CSP checks
  - **Xcode 27.1** (iOS 18+) or **JDK 21 + Android SDK `android-37.2` + Go** (Android 10+) for mobile samples

## Installation

### Build from source (available now)

```sh
git clone https://github.com/datamonsterr/orbist.git
cd orbist
cargo build --locked --workspace
```

Built binaries live in `target/debug/orbist` (desktop + `--headless`) and `target/debug/orbist-headless`.

### Install a release

The Linux, WSL and Windows installers ask for a channel and default to stable. Pass `--channel stable` or `--channel nightly` (`-Channel` on Windows) to skip the question. They verify SHA-256 checksums and minisign signatures; review [`install.sh`](./packaging/install/install.sh) or [`install.ps1`](./packaging/install/install.ps1) first if you prefer.

| Target | Command |
| --- | --- |
| macOS (desktop) | `brew install --cask orbister/tap/orbist` |
| Linux / WSL (desktop) | `curl -fsSL https://orbister.github.io/orbist/install.sh \| sh` |
| Linux / WSL (headless) | `curl -fsSL https://orbister.github.io/orbist/install.sh \| sh -s -- --headless --yes` |
| Windows (PowerShell 5.1+) | `irm https://orbister.github.io/orbist/install.ps1 \| iex` |

The Linux desktop installer checks the staged binary with `--version` before replacing Orbist. If libraries are missing, run the suggested package command or use `--headless` on servers. Desktop installs add an application menu entry and icon except on WSL without a display.

When the install directory is missing from `PATH`, the Unix installer offers to update bash, zsh or fish. Pass `--modify-path` to accept or `--no-modify-path` to decline. With `--yes` or no terminal it prints the command and leaves shell files alone. Preview with `--dry-run`. `orbist uninstall` removes the marked block and unchanged menu files.

Packages are on [GitHub Releases](https://github.com/orbister/orbist/releases): `.deb` (`sudo apt install ./orbist-*.deb`), `.dmg` for macOS and a per-user `.exe` installer for Windows. Builds are unsigned for now: on macOS right-click Orbist and choose Open; Windows SmartScreen may warn. The desktop checks for updates every six hours and offers them from a banner; pick Stable or Nightly in Settings.

### Mobile sample (iOS & Android)

Try the isolated local sample without credentials or live agent work (see [`docs/mobile.md`](./docs/mobile.md)):

- **iOS 18+**: open [`ios/Infinitary/Infinitary.xcodeproj`](./ios/Infinitary/Infinitary.xcodeproj) in Xcode, choose the `Infinitary` scheme, and run (`⌘R`).
- **Android 10+**: with a device or emulator connected, run:
  ```sh
  (cd android && ./gradlew :app:installDebug) && adb shell am start -n dev.orbist.android/com.orbist.app.MainActivity
  ```
- **Unix phone companion**: practice pairing and live message/card flows over a private LAN or tailnet address:
  ```sh
  cargo run -p orbist-mobile -- --bind <PRIVATE_IP>:8443
  ```

## Quick Start

### Desktop and headless service

- **Launch the desktop shell** (over fixture data during foundation stage):
  ```sh
  cargo run -p orbist-desktop
  ```
- **Inspect headless commands** (`coordinator`, `worker`, `standby`, `witness`, `service-unit`, `mcp`, `request-desktop`, `allow-desktop`, `forget-desktop`, `remote-key`, `remote-join`, `remote-leave`, `remote`, `system1-token`):
  ```sh
  cargo run -p orbist-headless -- --help
  ```
- **Standalone System 1 hooks & MCP proxy** (when using installed `orbist`):
  ```sh
  orbist hook claude UserPromptSubmit
  orbist mcp-proxy -- <command> [arguments...]
  ```
- **Preview the GPUI interactive design**: open [`design/gpui-redesign/orbist.html`](./design/gpui-redesign/orbist.html) in a browser.

### Configure accounts and machines

[Orbist home](docs/orbist-home.md) lets managed accounts inherit a reviewed Git configuration. Start with `orbist --headless config diff --repo PATH`. Use `config migrate` to preview an existing agent-home checkout or local machine before importing it. Review local files for secrets before sharing.

### Debug a run

Start `orbist --debug` for the desktop or `orbist --headless --debug coordinator` for a coordinator (`orbist-headless --debug coordinator` when built from source). Set `TRACE_ID` to the 32-character ID printed to stderr:

```sh
scripts/debug-trace --list
scripts/debug-trace --summary "$TRACE_ID"
scripts/debug-trace "$TRACE_ID"
scripts/debug-trace --jsonl "$TRACE_ID"
```

Pass the ID to [the debug-trace skill](./.agents/skills/debug-trace/SKILL.md) to investigate failures. Traces write compact JSON Lines to `~/.orbist/traces/<id>.jsonl` (override with `ORBIST_TRACE_DIR`, capped at 8 KiB per string / 32 MiB per trace). Review and delete traces when finished.

## Where Decisions Live

- **[Placement (`crates/routing`)](./crates/routing)**: deterministic eligibility and ranking across machines and accounts. The coordinator revalidates identity, configuration, and capacity at dispatch and reserves work once.
- **[Permissions (`crates/policy`)](./crates/policy)**: resolves what a worker or action may do. Network reachability alone grants no authority.
- **[Domain (`crates/domain`)](./crates/domain)**: models Global and project navigation, handoff evidence, and task-key behavior alongside [recorded examples](./parity).
- **Execution binding**: Orbist owns task identity, placement, consent, and recovery. An adapter must honor the selected machine, account, and model or return a refusal.

## Develop & Verify

Run the full repository gate from a Git checkout (checks spec/design references, formatting, clippy, scenario coverage, trace coverage, and tests using committed fixtures without live logins or tailnets):

```sh
scripts/check
```

Useful targeted commands while iterating:

- `scripts/check --quick` — fast structural, format, and xtask checks (skips Clippy and workspace tests)
- `cargo test -p orbist-routing` — focused placement tests
- `cargo xtask snapshot` — offscreen GPUI visual capture (requires GPU + Chromium)

See [`docs/development.md`](./docs/development.md) for the full workflow and [`docs/acceptance.md`](./docs/acceptance.md) for implemented vs. open journeys.

## Documentation

- [Product specification](./docs/product.md)
- [Acceptance map](./docs/acceptance.md)
- [Development setup](./docs/development.md)
- [Mobile guide & verification](./docs/mobile.md)
- [Release plan](./docs/release.md)
- [GPUI design spec](./design/gpui-redesign/design.md) & [interactive reference](./design/gpui-redesign/orbist.html)

## Reference Revisions

| Source | What to carry forward |
| --- | --- |
| [Infinitary](https://github.com/infinitary-labs/infinitary-apps) | Product behavior and wire contracts (adopted fixtures and notices; see [original notices](./notices/)). |
| [Orbist redesign](./design/gpui-redesign/canvas) | Preserved design canvas, visual tokens and brand. |
| [Sorcar](https://github.com/datamonsterr/sorcar/tree/5c0aa87df5a0759a148f5e8ef49af0a89872bcbe) | Reference only (no code adopted): GPUI kit, diff/terminal layout and supervisor client reference. |
| [Orca](https://github.com/stablyai/orca/tree/c19ce4fcc3c412d771d19264180d0866e9598f4f/src/shared/agent-launch/permissions) | Reference only (no code adopted): workspace trust, permission scope, worktrees, instant account switching (`Auto`/`Pinned`/`system`), shared Codex session layout across `CODEX_HOME`, and `agy acp` steering (`session/prompt` with `session/cancel` fallback). |
| [Orca speech](https://github.com/stablyai/orca/tree/d933089ca2bbc3779eaa61726398a50f4b61e706/src/main/speech) | Rust port of cloud transcription, compatible provider and key storage, verification and target selection. [MIT notice](notices/orca-MIT.txt). |
| [SO](https://github.com/datamonsterr/so/tree/446d988220f8554d493c6517c468e47d2efaf9cf/crates/so-router/src) | Reference only (no code adopted): separating eligibility from ranking and fencing single-holder login leases by epoch. Orbist owns its orchestrator and native drivers and runs without SO. |
| [rust-anything](https://github.com/erkamyaman/rust-anything/tree/fab11cb103f811d3c2a2870866614c708a5a3df2) | Reference only (no code or fixtures adopted): methodology reference for recording deterministic TypeScript results when changing the baseline. |

## Delivery & Notices

- PRs and pushes to `main` run [`ci.yml`](./.github/workflows/ci.yml). Manual runs and `v*` tags produce a source archive with SHA-256 checksums (no signed desktop binaries yet).
- [Android](./.github/workflows/mobile-android.yml) and [iOS](./.github/workflows/mobile-ios.yml) workflows filter on mobile changes; see [mobile verification](./docs/mobile.md#verification) and [privacy](./docs/mobile.md#privacy).
- Third-party and upstream notices live in [`notices/`](./notices/).
