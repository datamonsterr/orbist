# Development setup

Use Git, Bash, Python 3 and rustup. Cargo reads [the toolchain pin](../rust-toolchain.toml) and [lockfile](../Cargo.lock). The gate needs no live accounts. On machines with the `heavy` limiter, prefix builds and checks with `heavy` except for `scripts/check --local`, which invokes it internally.

`scripts/check` runs `cargo --locked xtask scenarios --require-all --no-pending`. Every test referenced in `docs/edge-cases/` must exist, and no scenario may be marked pending.

## Debug trace coverage

Run `CHECK_BASE=origin/main cargo --locked xtask trace-coverage` to check a branch. Both `scripts/check --quick` and CI enforce the rule. Without `CHECK_BASE`, the check uses the common ancestor of `HEAD` and `origin/main`, or `HEAD` when the remote branch is unavailable.

The check compares Rust function bodies under `crates/*/src`, including methods, default trait implementations and untracked files. Tests, simulations, the trace recorder and xtask are outside this check.

Use `orbist_trace::event!("run.queued", "task": task)` at the transition. Use the full path and a literal dotted event name. Record safe identifiers and outcomes. Exclude credentials, unsent text, environment values and raw tool or network payloads. The desktop bridge uses `orbist_trace::record` to forward existing events.

For a helper, frequent poll or sensitive operation, give a specific reason in that function, for example `orbist_trace::skip!("The caller records the result after commit")`. A skip emits nothing. Blank reasons, placeholders and traces in another function or a test fail the check. When a crate first uses these macros, add `orbist-trace = { path = "../trace" }` to its dependencies.

Handle new operations explicitly in the [service](../crates/headless/src/service/trace.rs) and [phone](../crates/headless/src/phone/mod.rs) matches. Keep them exhaustive so new variants require a choice. The syntax check cannot prove which branches run or what data reaches the trace. Test the actual events and confirm prohibited data stays out of the recording.

## Orca and SO

Open the checkout in Orca. Check `so status`, `so doctor`, `gh auth status` and `git ls-remote origin HEAD`. Reserve the coordinator in `orchestrator.reserved_accounts` and leave SO routing on auto. Keep provider, GitHub and Tailscale credentials in their device stores.

For automatic copies, create a private, untracked `.env` in the primary checkout. Include only settings every trusted worktree may read. Run once from the checkout with existing directories you control.

```sh
scripts/worktree-env "$HOME/orca/workspaces/orbist" "$HOME/dev/orbist-worktrees"
```

The shared Git post-checkout hook copies to new worktrees below these roots, including SO runs. It leaves existing files and hooks alone. Older branches also need `/.env` and `/.env.worktree-*` in Git's shared `info/exclude` if their ignore rules lack them. Run `scripts/worktree-env-test` for disposable tests. Copies do not sync or load automatically.

On the configured Linux workstation, Cargo uses separate targets and a shared sccache. The two `heavy` slots each allow six CPU cores. The user timers `disk-clean.timer` and `cargo-target-prune.timer` handle idle build output, clean merged SO worktrees and stale incremental cache. Check `disk-clean clean --dry-run` before manual cleanup.

## Instruction to merge

1. Coordinator records the UTC timestamp of the first implementation instruction. Fetch and sync with `origin/main` before SO fanout and again before opening the PR.
2. SO agents run affected tests and return results with their commits. The coordinator owns integration. Run `heavy scripts/check --quick` locally before costly integration.
3. After final sync and edits, the coordinator runs `CHECK_BASE=origin/main scripts/check --local` once on the integrated result to include PR whitespace. With `flock`, this takes the shared repository lock before requesting a `heavy` slot. Without `heavy`, it runs the same full checks directly. Omit the quick check prefix if `heavy` is unavailable. Report failures and use targeted diagnostics. Keep full CI coverage unchanged.
4. Share the ready PR immediately. While responsible, run `gh pr checks --watch --fail-fast` and surface blockers promptly. Merge only with explicit authorization and all required checks passing on the reviewed head. Never bypass checks.

Target half the elapsed time from instruction to merge. Run `scripts/pr-cycle PR=UTC_ISO_TIMESTAMP ...` with PR numbers and recorded starts for each cohort. Compare mean totals for completed PRs of the same scope, including all wait time. Report open PRs separately.

## CI workflow

[CI](../.github/workflows/ci.yml) starts with script tests, spec references, formatting, Rust comments, trace coverage, `scenarios --require-all` and visual verdicts. Pending scenarios allow platform jobs to start but fail the stricter `scenarios --require-all --no-pending` check in Linux’s `scripts/check --skip-gates`. The flag requires GitHub Actions. Local checks are unchanged. Linux, licenses and selected platform jobs run in parallel. The required `check` job verifies each result, including both Windows shards, and accepts only planned skips.

On PRs, changes limited to `docs/`, `site/`, `design/`, `release-notes/` and root Markdown files skip macOS and Windows. Release boundary runs for changes under `crates/` or `packaging/`, either root Cargo manifest or lockfile, `rust-toolchain`, `rust-toolchain.toml` or the CI workflow itself. Unknown diffs keep platform and release checks enabled. Label changes alone do not trigger CI. To run the extended model search for a PR, add the `model-sweep` label and push a commit, or run the workflow manually on the PR branch (`workflow_dispatch` runs all checks). Main pushes, version tags, manual runs and the nightly run at 03:17 UTC include all these checks.

Windows splits the nextest suite across two 25-minute jobs. macOS retries failed nextest tests once and reports flaky passes. Both run doctests separately. Linux retries desktop dependency installation up to three attempts. Rust caches are shared per OS and job profile. Only main saves them.

Set repository variables `ORBIST_RUNNER_LINUX` and `ORBIST_RUNNER_LINUX_LARGE` to `blacksmith-4vcpu-ubuntu-2404` for ordinary and build jobs respectively. Both default to `ubuntu-24.04`. The release matrix also uses `ORBIST_RUNNER_LINUX_ARM` = `blacksmith-4vcpu-ubuntu-2404-arm` (fallback `ubuntu-24.04-arm`), `ORBIST_RUNNER_MACOS_ARM` = `blacksmith-6vcpu-macos-27` (fallback `macos-15`) and `ORBIST_RUNNER_WINDOWS` = `blacksmith-4vcpu-windows-2025` (fallback `windows-2025`). Intel macOS and Windows arm64 stay on GitHub-hosted `macos-15-intel` and `windows-11-arm`. Fork PRs always use GitHub-hosted Linux and skip self-hosted iOS jobs. CI keeps GitHub-hosted `macos-15` and `windows-2025`.

### CI journeys

The `journeys` job calls the [journeys workflow](../.github/workflows/journeys.yml), which has two jobs on GitHub-hosted `ubuntu-24.04`. It runs and is skipped together with macOS and Windows. `containers` builds the release binaries and makes the runner the container host by pointing SSH for `tophost` at localhost ([`ci-container-host`](../.agents/skills/multidevice-test/scripts/ci-container-host)). It serves the release to the containers as `file://` and runs [`ci-journeys`](../.agents/skills/multidevice-test/scripts/ci-journeys), which calls `run-round --tier containers --strict` with seed `20261215`, no Tailscale key and no provider credentials. `desktop-walk` renders the J12 states under xvfb with Mesa's software Vulkan driver and compares them with the stored fixtures in `crates/desktop/tests/fixtures/j12`: a fixture fails when more than 1% of its pixels differ by more than 24 in any channel. Both jobs upload their evidence when they fail.

The container round covers J01, J01b and J02 to J10 over three coordinator rotations and takes about seven minutes after the build, so every PR runs the whole set. The job builds the binaries inside Debian 11, as the release does, so they run on the stock Debian 12 and Ubuntu 22.04 images in J01b. To run it locally, use `scripts/ci-journeys` from a checkout with release binaries, Docker and SSH access to the container host. To record new J12 fixtures after an intended UI change, download the `desktop-walk` artifact from the failing run into `crates/desktop/tests/fixtures/j12`, or run the test under the same driver with `ORBIST_UPDATE_J12=1`.

## Desktop

`cargo run -p orbist-desktop` opens the native shell over fixture data.
Use `cargo xtask snapshot [STATE ...]` for focused iteration. Before UI handoff, capture full evidence with `cargo xtask snapshot`, which renders every state in [visual-states.toml](../design/gpui-redesign/visual-states.toml) offscreen to `target/visual/<state>.png` and its canvas boards to `<state>.reference.png`.
It needs a GPU adapter and Chromium; set `CHROMIUM` to use another browser binary.

### Live testing with dev-watch

On Linux (kernel 5.3+, Python 3.9+), run `scripts/dev-watch -- --debug` to build and launch immediately, then rebuild after saves under `crates/`, `src/` or either root Cargo file. The default incremental dev build **replaces your installed `~/.local/bin/orbist`**. Use `--prefix DIR` for a custom installer prefix or `--release` for optimized builds. Put watcher options before `--`.

The watcher reuses the running desktop's arguments unless you supply new ones. Run with the same data directory settings as your desktop. The desktop restarts its own local service on the first build and after changes outside `crates/desktop/`. Independent headless services stay running. Failed builds leave the app running. Ctrl+C stops watching and leaves the last build installed and running.

### Personal cloud

The desktop reads the optional cloud view from the local service. An older home can omit this view. The default service starts on Local without account credentials. A host with configured providers can call [`start_with_cloud`](../crates/headless/src/lib.rs) and supply a factory that opens [`CloudRuntime`](../crates/headless/src/service/cloud.rs) for its state directory. Supply only resources authorized for that workspace. Reopen durable stores on restart and keep unlocked proof material in the host process. Unconfigured services refuse operations that need external authorization.

[Live desktop tests](../crates/desktop/tests/live_cloud.rs) show how to supply a verified copy or a deterministic identity client to an embedded home. The four visual states are `sign-in`, `settings-personal-cloud`, `settings-device-health` and `card-machine-setup`.

## Agent launches in tests

Agent programs resolve through [`Programs`](../crates/engine/src/execution/programs.rs).
Only the `orbist` and `orbist-headless` binaries search the computer's `PATH`; a test binary gets nothing from `Programs::installed()`.
Tests use `Programs::confined`, which takes a folder inside the temporary directory and fails on any program that resolves outside it ([refusal tests](../crates/engine/tests/r01_drivers.rs)).
There are no live-account agent tests.

## Checks by [acceptance case](acceptance.md)

Count a capability as covered only when at least one linked test drives the production implementation reachable from a fresh install through the desktop, mobile app or CLI. Label tests using recorded or fake adapters as supporting evidence only.

- **I01, I08, R01** — Run `INFINITARY_DIR=/path/to/infinitary-fork scripts/record-parity --check` with Node 24 and npm. The checkout must contain the [pinned commit](../parity/infinitary.lock). This checks task keys only. Session recovery, store migrations and adapter binding still need live journeys.
- **I02, I05, I09, N01** — Open the [preview](../design/gpui-redesign/orbist.html) in Chromium. For native GPUI 0.3 on Debian use `build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libfontconfig1-dev libfreetype-dev`. Native accessibility, tool isolation and diagnostics need the running app.
- **I03, I04, I06, N03, N04, N07** — Use focused Cargo tests for `orbist-domain`, `orbist-policy` and `orbist-routing`. Exercise provider access, delivery, revocation, sync and measured capacity only with disposable accounts and projects.
- **I07, N02, N05, N06** — Verify peer identities with Tailscale and pinned SSH host keys. The command below runs compiled Rust tests on two Linux x86-64 hosts. Pairing, phone clients, failover and interrupted effects still require the connected runtime.
- **R02** — The repository gate checks source, design references and Rust tests. Native packaging and updates need separate platform tests.

## Visual verdicts

`cargo xtask verdicts` reads `visual-states.toml` and `design/gpui-redesign/verdicts/<state>.md`. It fails on a state with no verdict file, a `fail` verdict, no `Majors: <n>` line, or a count above zero. A verdict whose `Desktop tree:` line differs from the `crates/desktop` tree hash is reported as stale without failing.

## Remote smoke tests

Use trusted code and authorized test hosts. Only compiled test binaries travel over SSH. They can include embedded fixtures and build paths. Tests run as the SSH user or as `nobody` for root logins. Hosts need a shell, tar, executable temporary storage and `setpriv` for root. This runs no doctests. For different glibc versions use static musl binaries.

```sh
rustup target add x86_64-unknown-linux-musl
CARGO_BUILD_TARGET=x86_64-unknown-linux-musl scripts/test-ssh worker-a worker-b
```
