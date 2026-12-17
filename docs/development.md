# Development setup

Use Git, Bash, Python 3 and rustup. Cargo reads [the toolchain pin](../rust-toolchain.toml) and [lockfile](../Cargo.lock). The gate needs no live accounts. On machines with the `heavy` limiter, prefix builds and checks with `heavy` except for `scripts/check --local`, which invokes it internally.

`scripts/check` runs `cargo --locked xtask scenarios --require-all --no-pending`. Every test referenced in `docs/edge-cases/` must exist, and no scenario may be marked pending.

## Mobile CI

[Android](../.github/workflows/mobile-android.yml) and [iOS](../.github/workflows/mobile-ios.yml) populate caches only on pushes to main. A first run or eviction can exceed five minutes. Compare warm job durations in Actions after a successful main run. Check cache hits, Gradle task timings and Xcode package compile steps before attributing a slowdown to tests.

PR updates cancel superseded mobile and Pages runs. Android device PRs still require the same-repository `device-test` label. Keep phone cleanup serialized. Main rebuilds changed cache inputs. Otherwise [mobile_reuse.py](../scripts/mobile_reuse.py) checks the merged PR, latest successful workflow attempt and required jobs. The PR head, tested merge SHA recorded in the run title, and main commit must resolve to the same Git tree. Run 49959498520 illustrates why both SHAs matter. Actions reported head `2eae9b6` but checked out `56289e4`. Missing evidence, including an unavailable merge commit, means rebuild. Tags and manual releases always run.

[Android setup](../scripts/ci-android/action.yml) uses preinstalled packages when available, otherwise restores API 37.2 and the script-pinned NDK or installs them with sdkmanager. setup-gradle handles the wrapper distribution and Gradle caches. Go caches contain the versioned toolchain and module downloads. Rust uses the repository pin per OS and architecture. Pages uses the pnpm store keyed by Node version, package manifest and lockfile. Frozen installs, both site builds, browser checks and deploy permissions are unchanged.

Android caches the three JNI libraries together. `scripts/build-android-tailscale.sh --print-cache-key` fingerprints the Go toolchain, module tree and script, including NDK and ABI settings. Gradle still checks the stamp and every library. Both test tasks rerun even with a warm Gradle build cache. Three 1 GiB app test workers reduced local execution from 73 to 61 seconds across 306 tests and 161 screenshots. Gradle limits forks to available workers. Keep configuration caching opt-in for repeated debug invocations. CI runs the combined graph once per checkout.

iOS runs host tests and device builds concurrently on PRs and main. SwiftPM and Xcode restore incremental builds for matching toolchains, paths and package pins. The [device builder](../scripts/ci-ios-device) and host test script fingerprint build options independently of workflow edits. The device build uses one build job per logical CPU. Simulator tests and device verification share pinned SourcePackages checkouts. Keep simulator tests serial and preserve the XCTest pass checks for the phone interaction. Each incremental build key includes its source tree. When a previous tree seeds the build, only files with unchanged contents, path and mode recover their timestamps. Xcode relinks the app and SwiftPM runs the full suite. PR and main device builds keep [Xcode’s compilation cache](https://developer.apple.com/documentation/xcode/build-settings-reference#Enable-Compilation-Caching) in DerivedData. If a runner image change invalidates the SDK stat cache, check the compiler cache diagnostics and build timing summary for actual reuse. A cache miss after a successful save with the same key can indicate eviction. Check repository cache usage before tuning compiler flags. The iOS archive key includes the builder that pins the complete upstream Git tree. Tags and manual runs wait for host tests before building the device app from scratch and packaging it. See [mobile verification](mobile.md#verification) for local commands.

### Runner budget

Times exclude queueing. Estimates use Android runs 49959498508 and 49954643149 (222 and 218 seconds in Gradle) and iOS runs 49959498520 and 49954643203 (551/698 seconds cold and 61/82 seconds warm in host tests/device build). The warm iOS sample predates PR-only coordinator and simulator work. Measure those separately. The five shared macOS slots can queue busy PRs.

| Job | Default runner | Expected warm wall time | Paid Blacksmith minutes |
| --- | --- | --- | --- |
| Mobile reuse checks, iOS result | ubuntu-24.04 | <30 s | 0 |
| Mobile Android | ubuntu-24.04 | 3–5 min | 0 |
| iOS host / device | xcode-27 | ~2.2 / ~1.9 min plus PR-only tests | 0 |
| iOS device-after-host | xcode-27 | clean build, allow 10–15 min | 0 |
| Android device build / phone | ubuntu-24.04 / android-phone | unmeasured, 60 / 30 min limits | 0 |
| Mobile release preflight / Android / iOS | ubuntu-24.04 / ubuntu-24.04 / xcode-27 | signed builds unmeasured | 0 |
| Pages build / deploy | ubuntu-24.04 | ~65 / 14 s | 0 |
| System 1 evaluate | ubuntu-24.04 | ~8 s | 0 |

For a paid Android comparison set `ORBIST_RUNNER_ANDROID` to `blacksmith-8vcpu-ubuntu-2404` or `blacksmith-16vcpu-ubuntu-2404` and compare warmed Gradle timings and billed minutes on the same revision. Forks always use GitHub-hosted Ubuntu. Keep Xcode on GitHub until a hosted probe confirms `/Applications/Xcode_27.1.app`, SDKs and simulator availability on an alternative runner.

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

[CI](../.github/workflows/ci.yml) starts with script tests, spec references, formatting, Rust comments, trace coverage, `scenarios --require-all` and visual verdicts. Missing test references fail before fanout. Pending scenarios fail the stricter `scenarios --require-all --no-pending` check in Linux lint. The GitHub Actions-only `scripts/check --ci-lint` runs Clippy and remaining repository checks, skipping completed gates and Rust tests covered by the matrix. Local `scripts/check` still uses Cargo alone.

The [inventory](../scripts/ci_tests.py) assigns packages and lists every test target. Gates compare it with Cargo metadata and reject missing, duplicate or stale targets. Linux app runs desktop and headless, and Linux core covers the remaining workspace. On macOS and Windows, app runs headless, store and native installers. Core tests engine, net and protocol. Fleet runs in macOS core and on a dedicated Windows runner.

Each job runs [nextest](../.config/nextest.toml) once without retries or fail-fast, then Cargo doctests with the same package and feature selection. The account binaries share a serial group. Manual live journeys reuse the build with a single-binary filter and isolated fixture variables. Windows also compiles all desktop test targets and runs the library pipe timeout tests in that build. Windows CI tests use the toolchain’s bundled LLD linker. Shipped Windows releases still use the default MSVC linker.

The CI release build uses sccache for workspace libraries only. It keys the cache on the desktop locale tree as well as compiler inputs because the translation macro reads files directly. The final executable still links locally with the release profile. Only main can populate this cache. At 350 MB of sccache entries or when usage data is incomplete, the build reads existing entries without adding more.

The release build uploads the production binary for one day. The boundary job builds the development control, checks both markers and exercises the downloaded binary under Xvfb. It reads the Linux app dependency cache. Three model jobs run the extended searches. Three data voters and two machines each get a runner. The witness and equal-generation cases run sequentially on the third runner. Each search runs four seeds concurrently.

The required `check` job verifies every result. Gates (including licenses), lint, Linux tests and the model sweep run on every PR and push, manual runs and the nightly run at 03:17 UTC. Only PRs can skip platform and release checks. Changes limited to `docs/`, `site/`, `design/`, `release-notes/` and root Markdown skip the platform matrix and Windows desktop. Both release jobs run for changes under `crates/` or `packaging/`, either root Cargo manifest or lockfile, `rust-toolchain`, `rust-toolchain.toml` or the CI workflow itself. Unknown diffs keep both sets of checks enabled. After verification, `check` packages source on manual dispatch and version tags.

The [CI cache action](../.github/actions/ci-rust-cache/action.yml) keeps one Cargo index and crate archive cache per OS and lockfile. The app job populates it. Compiled dependencies and timestamp-sensitive native sources stay separate by OS, package selection and build profile. Bump the shared key when changing a selection because rust-cache ignores `key` when `shared-key` is set. Windows mounts Cargo home and build output on a ReFS Dev Drive outside the checkout.

Linux attempts desktop dependency installation up to three times. After the org move, set repository variables `ORBIST_RUNNER_LINUX` for ordinary Linux jobs and `ORBIST_RUNNER_LINUX_LARGE` for lint, Linux tests, both release jobs, model sweep to their Blacksmith runner labels. Each defaults independently to `ubuntu-24.04`. Fork PRs always use GitHub-hosted Linux and skip iOS jobs. CI keeps GitHub-hosted `macos-15` and `windows-2025`.

## Desktop and source releases

[Release](../.github/workflows/release.yml) owns the `v*` tag trigger. On tags and manual dispatch it resolves version, channel and signing mode alongside a call to the full CI workflow. CI retains the caller event, so PR filters never apply and tag pushes leave `CHECK_BASE` empty. CI concurrency uses the workflow name, event and ref, separate from the release lock on the ref.

After both jobs succeed, dry runs (`preview`) and signed tags (`release`) run ten clean builds on paid Blacksmith runners because cold builds exceeded five minutes. Only version tags and manual dispatch can start this workflow. Never run fork PR code on paid runners. Keep GitHub-hosted fallbacks for PR workflows and skip iOS jobs on forks.

Linux uses `blacksmith-16vcpu-ubuntu-2404` for x86_64 and `blacksmith-16vcpu-ubuntu-2404-arm` for arm64. Windows uses `blacksmith-16vcpu-windows-2025` for both architectures. macOS uses `blacksmith-12vcpu-macos-15` with Xcode 16.4 and the macOS 15.5 SDK from the previous hosted images. The minimum macOS deployment targets remain 10.12 on Intel and 11.0 on Apple Silicon.

The pinned Rust toolchain cross-compiles Intel Mac binaries on Apple Silicon and Windows ARM64 on x86_64. Rosetta runs the Intel desktop version and headless help checks. Six GitHub-hosted native installer jobs follow the builds so `windows-11-arm` can download and run the ARM64 executable with `--version`.

Each Linux and macOS architecture builds desktop and headless separately. Windows builds desktop only. Linux builds and checks each executable in Debian 11 for glibc 2.31 compatibility. Never reuse the cached CI boundary binary for distribution.

Once all builds and installer tests pass, each platform downloads its own unsigned binaries, restores executable permissions on Unix, signs when enabled and archives them. Linux smoke tests both archives on Debian 12 and Ubuntu 22.04. Only unsigned, non-preview tags skip these matrices for a source-only release. Packaging verifies the archives, [release notes](release.md), manifests and checksums before tag publication. Dry runs stop at the release artifact.

### CI journeys

The `journeys` job calls the [journeys workflow](../.github/workflows/journeys.yml), which has two jobs on GitHub-hosted `ubuntu-24.04`. It runs and is skipped together with macOS and Windows. `containers` builds the release binaries and makes the runner the container host by pointing SSH for `tophost` at localhost ([`ci-container-host`](../.agents/skills/multidevice-test/scripts/ci-container-host)). It serves the release to the containers as `file://` and runs [`ci-journeys`](../.agents/skills/multidevice-test/scripts/ci-journeys), which calls `run-round --tier containers --strict` with seed `20261215`, no Tailscale key and no provider credentials. `desktop-walk` renders the J12 states under xvfb with Mesa's software Vulkan driver and compares them with the stored fixtures in `crates/desktop/tests/fixtures/j12`: a fixture fails when more than 1% of its pixels differ by more than 24 in any channel. Both jobs upload their evidence when they fail.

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
