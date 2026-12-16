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

[CI](../.github/workflows/ci.yml) checks scripts, formatting, Rust comments, scenario references, spec references and visual verdicts first. Missing test references fail `scenarios --require-all` before platform jobs start. Pending rows allow platform tests to run but fail `--no-pending` in the full Linux `scripts/check`. The `check` aggregate blocks merging if Linux fails.

For PRs and main pushes limited to `docs/`, `site/` or root Markdown files, the required `check` job accepts skips for macOS, Windows, release-boundary, model-sweep and journeys. Tags, manual runs and unknown bases require all five. Linux and license checks always remain required.

### CI journeys

The `journeys` job calls the [journeys workflow](../.github/workflows/journeys.yml), which has two jobs. `containers` builds the release binaries and makes the runner the container host by pointing SSH for `tophost` at localhost ([`ci-container-host`](../.agents/skills/multidevice-test/scripts/ci-container-host)). It serves the release to the containers as `file://` and runs [`ci-journeys`](../.agents/skills/multidevice-test/scripts/ci-journeys), which calls `run-round --tier containers --strict` with seed `20261215`, no Tailscale key and no provider credentials. `desktop-walk` renders the J12 states under xvfb with Mesa's software Vulkan driver and compares them with the stored fixtures in `crates/desktop/tests/fixtures/j12`: a fixture fails when more than 1% of its pixels differ by more than 24 in any channel. Both jobs upload their evidence when they fail.

The container round covers J01, J01b and J02 to J10 over three coordinator rotations and takes about seven minutes after the build, so every PR runs the whole set. The job builds the binaries inside Debian 11, as the release does, so they run on the stock Debian 12 and Ubuntu 22.04 images in J01b. To run it locally, use `scripts/ci-journeys` from a checkout with release binaries, Docker and SSH access to the container host. To record new J12 fixtures after an intended UI change, download the `desktop-walk` artifact from the failing run into `crates/desktop/tests/fixtures/j12`, or run the test under the same driver with `ORBIST_UPDATE_J12=1`.

## Desktop

`cargo run -p orbist-desktop` opens the native shell over fixture data.
Use `cargo xtask snapshot [STATE ...]` for focused iteration. Before UI handoff, capture full evidence with `cargo xtask snapshot`, which renders every state in [visual-states.toml](../design/gpui-redesign/visual-states.toml) offscreen to `target/visual/<state>.png` and its canvas boards to `<state>.reference.png`.
It needs a GPU adapter and Chromium; set `CHROMIUM` to use another browser binary.

### Personal cloud

The desktop reads the optional cloud view from the local service. An older home can omit this view. The default service starts on Local without account credentials. A host with configured providers can call [`start_with_cloud`](../crates/headless/src/lib.rs) and supply a factory that opens [`CloudRuntime`](../crates/headless/src/service/cloud.rs) for its state directory. Supply only resources authorized for that workspace. Reopen durable stores on restart and keep unlocked proof material in the host process. Unconfigured services refuse operations that need external authorization.

[Live desktop tests](../crates/desktop/tests/live_cloud.rs) show how to supply a verified copy or a deterministic identity client to an embedded home. The four visual states are `sign-in`, `settings-personal-cloud`, `settings-device-health` and `card-machine-setup`.

## Agent launches in tests

Agent programs resolve through [`Programs`](../crates/engine/src/execution/programs.rs).
Only the `orbist` and `orbist-headless` binaries search the computer's `PATH`; a test binary gets nothing from `Programs::installed()`.
Tests use `Programs::confined`, which takes a folder inside the temporary directory and fails on any program that resolves outside it ([refusal tests](../crates/engine/tests/r01_drivers.rs)).
There are no live-account agent tests.

## Checks by [acceptance case](acceptance.md)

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
