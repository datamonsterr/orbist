# Orbist

Use Global for a briefing across projects. Switch tabs to continue a project’s own conversation. Pair a worker directly or over an encrypted relay, set what it may run, and let the first mate place work. Routine progress stays on the board. Decisions that need you come back to the conversation.

**Foundation stage.** Try the [local sample](docs/mobile.md#run-the-sample) on iPhone or iPad (iOS 18+) or Android 10+. On Unix, [pair with the Rust companion](docs/mobile.md#pair-with-a-computer) to exchange messages, answer questions and annotate notes. A person replies from the terminal. The GPUI desktop and headless node use a separate [phone protocol](docs/adr/0007-phone-wire-and-trust.md). Native app integration with that protocol remains pending.

[Product requirements](docs/product.md) · [Migration inventory](docs/infinitary-coverage.md) · [GPUI design](design/gpui-redesign/design.md) · [Interactive reference](design/gpui-redesign/orbist.html) · [Brand and mark](design/gpui-redesign/canvas/Brand.dc.html)

See [remote work coverage](docs/acceptance.md#remote-work) and [headless commands](crates/headless/src/args.rs). Run `orbist-headless` with `worker-configure`, `enroll`, `remote-routes`, `retire` or `system1-token` followed by `--help`.

## Develop

See [development setup](docs/development.md). Open `design/gpui-redesign/orbist.html` in a browser for the standalone design preview with sample data. The [acceptance map](docs/acceptance.md) separates implemented rules from the journeys still needed.

Install Rust with rustfmt and Clippy. Run from a Git checkout with Bash and Python 3.

```sh
scripts/check
```

The gate checks the product and design references, runs tests once and reports independent failures together. A compiler error can prevent affected tests from starting. Use `cargo test -p orbist-routing` to focus on placement while editing. Normal tests replay committed examples without Node, agent logins or a live tailnet.

### Debug a run

Start `orbist --debug` for the desktop or `orbist --headless --debug coordinator` for a coordinator. When built from source, `orbist-headless --debug coordinator` does the same. Installers ship only `orbist`. Keep your usual node arguments. Set `TRACE_ID` to the 32-character ID printed to stderr. Use `--summary` to check errors, gaps and unanswered requests without displaying messages.

```sh
scripts/debug-trace --list
scripts/debug-trace --summary "$TRACE_ID"
scripts/debug-trace "$TRACE_ID"
scripts/debug-trace --jsonl "$TRACE_ID"
```

Pass the ID to the [debug-trace skill](.agents/skills/debug-trace/SKILL.md) to investigate a failure. The desktop records events from its local service while connected. A remote computer needs its own debug launch. Match the task and session across traces.

Each launch writes compact JSON Lines to `~/.orbist/traces/<id>.jsonl`. Set `ORBIST_TRACE_DIR` for both the app and the reader to choose another private directory. Each string is bounded to 8 KiB. A trace stops collecting at 32 MiB and marks the loss. Logs can include submitted messages and replies even with credential masking. Review before sharing and delete the file when finished.

## Where decisions live

- [Placement](crates/routing) chooses among eligible machines from a snapshot. The active coordinator must revalidate identity, configuration and capacity at dispatch and reserve work exactly once.
- [Permissions](crates/policy) resolves what a worker may do. A network connection alone grants no authority.
- [Domain](crates/domain) models Global and project navigation, checks handoff evidence, and preserves task-key behavior with [recorded examples](parity). To check the reference answers, run `INFINITARY_DIR=/path/to/infinitary-fork scripts/record-parity --check` with Node 24 and npm installed.

Orbist owns task identity, placement, consent and recovery. An execution adapter must honor the selected machine, account and model or return a refusal. A second router silently changing the selection would invalidate the user's approval.

## Reference revisions

| Source | What to carry forward |
| --- | --- |
| [Infinitary fork](https://github.com/datamonsterr/infinitary-apps/tree/9a264649d50f83aa83a28be23c86149672cfe161) | Product behavior and wire contracts. See [original notices](notices/). |
| [Orbist redesign](https://github.com/datamonsterr/infinitary-apps/tree/bd9e59befa2fc7ddd17a1a6239a2b3c3cd397c38/design/gpui-redesign) | Original canvas, visual tokens and brand. Orbist's current interaction guide records subsequent decisions. |
| [Sorcar](https://github.com/datamonsterr/sorcar/tree/5c0aa87df5a0759a148f5e8ef49af0a89872bcbe) | Recorded examples and Rust replay. Evaluate the GPUI kit and supervisor client when connecting the desktop. |
| [Orca](https://github.com/stablyai/orca/tree/c19ce4fcc3c412d771d19264180d0866e9598f4f/src/shared/agent-launch/permissions) | Workspace trust, permission scope, worktrees, instant account switching (`Auto`/`Pinned`/`system`), shared Codex session layout across `CODEX_HOME` directories and `agy acp` steering via concurrent `session/prompt` with `session/cancel` fallback. Remote execution requires explicit grants. |
| [SO](https://github.com/datamonsterr/so/tree/446d988220f8554d493c6517c468e47d2efaf9cf/crates/so-router/src) | Reference only for separating eligibility from ranking and fencing single-holder login leases by epoch. Orbist owns the orchestrator and native drivers and runs without SO. |
| [rust-anything](https://github.com/erkamyaman/rust-anything/tree/fab11cb103f811d3c2a2870866614c708a5a3df2) | Record deterministic TypeScript results when changing the baseline. |

## Delivery

Pull requests to main and pushes to main run the same gate. Manual runs and version tags matching `v*` also produce a source archive with SHA-256 checksums after the gate passes. Download the artifact from GitHub Actions. This workflow does not sign or distribute a desktop build.

[Android](.github/workflows/mobile-android.yml) and [iOS](.github/workflows/mobile-ios.yml) CI filter PRs and main pushes to related changes. See [mobile checks and private artifacts](docs/mobile.md#verification) and [privacy](docs/mobile.md#privacy). No public releases or hosted Orbist services are available.
