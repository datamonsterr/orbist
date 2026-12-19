# Development setup

Use Git, Bash, Python 3 and rustup. Cargo reads [the toolchain pin](../rust-toolchain.toml) and [lockfile](../Cargo.lock). The gate needs no live accounts. On machines with the `heavy` limiter, prefix builds and checks with `heavy` except for `scripts/check --local`, which invokes it internally.

`scripts/check` runs `cargo --locked xtask scenarios --require-all --no-pending`. Every test referenced in `docs/edge-cases/` must exist, and no scenario may be marked pending.

## Mobile CI

[Android](../.github/workflows/mobile-android.yml) and [iOS](../.github/workflows/mobile-ios.yml) populate caches only on pushes to main. A first run or eviction can exceed five minutes. Compare warm job durations in Actions after a successful main run. Check cache hits, Gradle task timings and Xcode package compile steps before attributing a slowdown to tests.

PR updates cancel superseded mobile and Pages runs. Android device PRs still require the same-repository `device-test` label. Keep phone cleanup serialized. Main rebuilds changed cache inputs. Otherwise [mobile_reuse.py](../scripts/mobile_reuse.py) checks the merged PR, latest successful workflow attempt and required jobs. The PR head, tested merge SHA recorded in the run title, and main commit must resolve to the same Git tree. Run 49959498520 illustrates why both SHAs matter. Actions reported head `2eae9b6` but checked out `56289e4`. Missing evidence, including an unavailable merge commit, means rebuild. Tags and manual releases always run.

[Android setup](../scripts/ci-android/action.yml) uses preinstalled packages when available, otherwise restores API 37.2 and the script-pinned NDK or installs them with sdkmanager. setup-gradle handles the wrapper distribution and Gradle caches. Go caches contain the versioned toolchain and module downloads. Rust uses the repository pin per OS and architecture. Pages uses the pnpm store keyed by Node version, package manifest and lockfile. Frozen installs, both site builds, browser checks and deploy permissions are unchanged.

Android caches the three JNI libraries together. `scripts/build-android-tailscale.sh --print-cache-key` fingerprints the Go toolchain, module tree and script, including NDK and ABI settings. Gradle still checks the stamp and every library. Both test tasks rerun even with a warm Gradle build cache. Three 1 GiB app test workers reduced local execution from 73 to 61 seconds across 306 tests and 161 screenshots. Gradle limits forks to available workers. Keep configuration caching opt-in for repeated debug invocations. CI runs the combined graph once per checkout.

iOS uses three concurrent Xcode jobs for same-repository PRs and main pushes. The host builds both Rust binaries together, runs the full SwiftPM suite serially and reuses the test bundle for the private coordinator. The simulator boots during cache restore and always runs the four UI tests. Main saves Rust dependencies and one simulator DerivedData baseline per SDK, project, package pins and build settings, excluding logs and index stores. SwiftPM and Xcode restore incremental builds for matching toolchains, paths and package pins. The [device builder](../scripts/ci-ios-device) and host test script fingerprint build options independently of workflow edits. The device build uses one build job per logical CPU. Simulator tests and device verification share pinned SourcePackages checkouts. Keep simulator tests serial and preserve the XCTest pass checks for the phone interaction. SwiftPM and device build keys include their source trees. When a previous tree seeds the build, only files with unchanged contents, path and mode recover their timestamps. Xcode relinks the app and SwiftPM runs the full suite. PR and main device builds keep [Xcode’s compilation cache](https://developer.apple.com/documentation/xcode/build-settings-reference#Enable-Compilation-Caching) in DerivedData. If a runner image change invalidates the SDK stat cache, check the compiler cache diagnostics and build timing summary for actual reuse. A cache miss after a successful save with the same key can indicate eviction. Check repository cache usage before tuning compiler flags. The iOS archive key includes the builder that pins the complete upstream Git tree. Tags and manual runs wait for host tests before building the device app from scratch and packaging it. See [mobile verification](mobile.md#verification) for local commands.

### Runner budget

Times exclude queueing. Estimates use Android runs 49959498508 and 49954643149 (222 and 218 seconds in Gradle) and iOS runs 49959498520 and 49954643203 (551/698 seconds cold and 61/82 seconds warm in host tests/device build). The warm sample predates the split. Run 49998887949 spent 279 seconds compiling the coordinator and about two minutes starting the simulator before cancellation during the UI step. Verify host and simulator estimates on a warm PR. The five shared macOS slots can queue busy PRs.

See the [combined CI runner estimates](#ci-runner-estimates) for job times and paid minutes.


## Debug trace coverage

Run `orbist --debug` to record desktop events and, on Unix, events from the attached local service. Use the desktop trace ID with `scripts/debug-trace --summary ID`. Each process writes its own private recording. The desktop passes `--debug` before the headless subcommand, including on loopback fallback. Remote hosts require a separate recording.

Closing the window leaves the service running and recording, and an ordinary launch never stops a running service. A debug desktop receiving `trace.off` restarts a coordinator with tracing only when the coordinator proves the desktop started it (the hidden `--desktop-started` launch flag) and reports itself idle: no unfinished or unreadable run, no sign-in in flight and no other connected desktop or phone. The desktop then waits for the old process to release `service.lock` and shows an error instead of relaunching if it does not. A hand-started, installed or older service never carries the flag, is never stopped by the desktop and gets the host instructions instead. If the service cannot confirm it is idle, Retry lets you review the work a restart will pause. For an installed Linux service, insert `--debug` before `coordinator` in the `ExecStart` line of `orbist.service`, then run `systemctl --user daemon-reload && systemctl --user restart orbist.service` when idle. Remove the flag and repeat those commands to stop recording.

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

[CI](../.github/workflows/ci.yml) starts scope and lint together. Scope validates the [test inventory](../scripts/ci_tests.py) against locked Cargo metadata and rejects missing, duplicate or stale targets. On PRs only, it compares both sides of renames between `CHECK_BASE` and the checked-out merge commit. Declared workspace dependencies include optional, target-specific, development and build edges. Every suite containing a changed package or a transitive dependent runs in full. The fleet sweep follows fleet, Windows desktop follows desktop, release checks follow desktop and xtask, and journeys follow both application binaries.

For the Rust suites, only `README.md` and `docs/development.md` are ignored. Other paths outside known crates, manifests, fixtures, assets, unknown or empty diffs and all non-PR events select everything. Several tests embed files from docs or other crates. Review these inputs before expanding the allowlist. Reproduce a selection with `GITHUB_EVENT_NAME=pull_request CHECK_BASE=origin/main python3 scripts/ci_tests.py --scope`. The required `check` job demands successful scope and lint, success for each selected job and a skipped result for each excluded job. Superseded PRs cancel. Main runs have independent concurrency groups.

Lint runs the script tests, dependency licenses and `scripts/check --ci-lint`, including formatting, Rust comments, trace coverage, strict scenario coverage, visual verdicts and Clippy. Only workspace tests move to the matrix. Linux app covers desktop and headless. Linux core covers the remaining workspace. On macOS and Windows, app runs headless, store and native installers. macOS core tests engine, and its fleet job tests fleet, net and protocol. Windows core tests engine, net and protocol, with a separate job for fleet.

Cargo uses the runner's available parallelism by default. [Nextest](../.config/nextest.toml) uses one thread per available CPU, schedules long enrollment cases early, serializes account binaries and runs without retries or fail-fast. Manual live journeys use one thread. Each suite also runs Cargo doctests with the same packages and features. Windows compiles all desktop test targets and tests library pipe timeouts with bundled LLD. Shipped Windows releases still use the default MSVC linker.

When journeys are excluded, the CI release build uses sccache for workspace libraries only. It keys the cache on the desktop locale tree as well as compiler inputs because the translation macro reads files directly. The final executable still links locally with the release profile. Only main can populate this cache. At 350 MB of sccache entries or when usage data is incomplete, the build reads existing entries without adding more.

The CI release build uploads the production binary for one day. The boundary job builds the development control, checks both markers and exercises the downloaded binary under Xvfb. It reads the Linux app dependency cache. Three model jobs run the extended searches. Three data voters and two machines each get a runner. The witness and equal-generation cases run sequentially on the third runner. Each search runs four seeds concurrently.

The [CI cache action](../.github/actions/ci-rust-cache/action.yml) shares registry archives and indexes per OS and lockfile. App populates them. Rust-cache handles Cargo git, extracted native sources and compiled dependencies by build family. Bump the shared key when changing a selection. Windows uses a ReFS Dev Drive. The locked aws-lc-sys crate includes prebuilt NASM objects. The [toolchain](../.github/actions/rust-toolchain/action.yml) cache uses OS, architecture, the complete pin including components, and any cross target. [CI tools](../.github/actions/ci-tool/action.yml) use exact binary versions. [Desktop packages](../.github/actions/desktop-libs/action.yml) use apt's resolved install plan, with three attempts for update and installation. PRs only restore these caches. Main writes them.

CI and journeys use GitHub-hosted runners unless a repository variable enables one of two local machines. Set `ORBIST_RUNNER_DAT_1=dat-1` for scope and check. Dispatches and tags keep both jobs hosted for source packaging. Set `ORBIST_RUNNER_DAT_HOME=dat-home` for only the two-machine model search. Clear either variable to return its jobs to `ubuntu-24.04` before taking a machine offline. Jobs already queued retain their labels. Fork PRs always use GitHub-hosted runners. The previous large Linux override no longer controls CI or journeys.

Use dedicated Linux x64 runner accounts without stored credentials. Both need Bash, Python 3, Git, curl and a writable home. Scope uses Cargo metadata without compiling. Check only uses Bash. The [Rust action](../.github/actions/rust-toolchain/action.yml) verifies the rustup installer checksum and installs the repository toolchain under `~/.local/share/orbist`. The model runner also needs GCC and pkg-config. It skips Actions caches and keeps `~/.cache/orbist/model` outside the checkout. Checkout cleans the workspace and disables credential persistence. Restrict access to trusted same-repository authors because jobs can modify persistent build state.

### CI runner estimates

Warm hosted ranges are observed PR times in minutes, excluding queueing. Cold ranges and the new macOS shards are planning estimates. CI and journeys consume zero Blacksmith minutes at 245 runs per month. The old macOS core took 4.5–6.8 minutes, including 114–220 seconds building and linking and 70–104 seconds testing. Splitting the test binaries between engine and fleet keeps macOS CI at three jobs. They share five hosted slots with three iOS jobs, so a full run can still queue. Confirm the new ranges after warming the dependency caches.

| Job | Runner | Warm minutes | Cold minutes |
| --- | --- | ---: | ---: |
| Scope / check | ubuntu-24.04 or dat-1 | <0.5 each | <2 each |
| Lint and licenses | ubuntu-24.04 | ~2 | 4–10 |
| Linux core / app | ubuntu-24.04 | 3.8–5.8 / 4.2–4.9 | 6–15 |
| Boundary-only build / boundary | ubuntu-24.04 | ~1.4 / ~3.6 | 16–20 / 6–15 |
| Model three voters / witness + equal | ubuntu-24.04 | ≤5 | 4–10 |
| Model two machines | ubuntu-24.04 or dat-home | ≤5 hosted, ~3–5 local | 4–12 |
| macOS core / fleet / app | macos-15 | ~4–6 / ~3–5 / 4.2–4.7 | 6–18 |
| Windows core / app / fleet / desktop | windows-2025 | 3.3–4.8 | 6–20 |
| Shared journey and boundary build | ubuntu-24.04 | ≤3.7 | 12–20 |
| Desktop walk / each of three rotations | ubuntu-24.04 | ≤3.7 | 4–12 / 2–5 |

| Other job | Runner | Typical time | Blacksmith minutes |
| --- | --- | ---: | ---: |
| Mobile reuse checks, iOS result | ubuntu-24.04 | <30 s | 0 |
| Mobile Android | ubuntu-24.04 | 3–5 min | 0 |
| iOS host with coordinator / simulator / device | xcode-27 | 3–5 / 3–5 / ~1.9 min | 0 |
| iOS device-after-host | xcode-27 | clean build, allow 10–15 min | 0 |
| Android device build / phone | ubuntu-24.04 / android-phone | unmeasured, 60 / 30 min limits | 0 |
| Mobile release preflight / Android / iOS | ubuntu-24.04 / ubuntu-24.04 / xcode-27 | signed builds unmeasured | 0 |
| Pages build / deploy | ubuntu-24.04 | ~65 / 14 s | 0 |
| System 1 evaluate | ubuntu-24.04 | ~8 s | 0 |

## Desktop and source releases

[Nightly](../.github/workflows/nightly.yml) checks main CI and skips unchanged commits. [Promote](../.github/workflows/promote.yml) tags an existing nightly commit. Both call [Release](../.github/workflows/release.yml) with a channel and tag. Identity resolves the tag once, validates its version and checks the latest main push CI run for that exact SHA. Only a completed success from this repository permits reuse. A miss or API error runs full CI and journeys against the resolved SHA, which can differ from the caller’s commit. Manual previews always run CI.

Every release builds ten binaries, including unsigned releases. Only build checkouts stamp workspace versions and lock records. Preview builds can cache downloads and the [Debian 11 builder](../.github/actions/release-debian/action.yml). Publication builds skip those caches. The unsigned archive jobs use `preview`, signed stable jobs use `release`, and signed nightlies use `nightly`. Tag creation, ledger access, publication and Pages run on GitHub-hosted Linux. See [release operations](release.md) for signing and channel policy.

[Release 49957163727](https://github.com/orbister/orbist/actions/runs/49957163727) took 24.6 and 22.0 minutes on native Intel Macs. [Desktop](https://github.com/orbister/orbist/actions/runs/49957163727/job/153993014988) and [headless](https://github.com/orbister/orbist/actions/runs/49957163727/job/153993025668) each ran Cargo once, taking 23m56 and 21m20 respectively. The nightly cross-build on Apple Silicon avoids the slower Intel hosts. [Windows x64](https://github.com/orbister/orbist/actions/runs/49957163727/job/153993007523) spent 20m09 compiling. Nightly uses a ReFS Dev Drive for Cargo home and target with the standard MSVC linker. The earlier 9.8-minute ARM64 job ran natively on `windows-11-arm`. Neither comparison isolates a single compiler or filesystem bottleneck.

To benchmark both changes, dispatch `release.yml` with `channel=nightly` and `dry_run=true`. Compare clean compilation and total job times separately. Only stable builds, including stable previews, use the three Blacksmith slots below.

Both macOS architectures use Xcode 16.4 and the macOS 15.5 SDK. The [hosted macos-15 image manifest](https://github.com/actions/runner-images/blob/main/images/macos/macos-15-arm64-Readme.md) lists `/Applications/Xcode_16.4.app`. The minimum macOS deployment targets remain 10.12 on Intel and 11.0 on Apple Silicon.

The pinned Rust toolchain cross-compiles Intel Mac binaries on Apple Silicon and Windows ARM64 on x86_64. Rosetta runs the Intel desktop version and headless help checks. Six GitHub-hosted native installer jobs run the same Python cases as the CI Rust wrapper directly after the builds so `windows-11-arm` can download and run the ARM64 executable with `--version`.

Each Linux and macOS architecture builds desktop and headless separately. Windows builds desktop only. Linux builds and checks each executable in Debian 11 for glibc 2.31 compatibility. Never reuse the cached CI boundary binary for distribution.

Hosted figures are historical cold times from release 49957163727. Measure cross-builds and ReFS on the new runners. For the smaller Blacksmith runners, estimate twice the [larger-runner dry run](https://github.com/orbister/orbist/actions/runs/49983950538) elapsed times for half the vCPUs. Intel macOS desktop and headless took 133 and 100 seconds on 12 vCPUs. Windows x86_64 took 222 seconds on 16 vCPUs. Verify these projections on a dry run. Release compilation stays clean even with warm downloads.

| Release job | Runner | Minutes per job | Blacksmith raw / normalized minutes per stable run |
| --- | --- | ---: | ---: |
| Identity / check / package / publish | ubuntu-24.04 | 0.1–1 | 0 |
| Installer / archive | Hosted Linux, Windows and macOS on both architectures | 0.25–1.25 | 0 |
| Linux x86_64 desktop / headless | ubuntu-24.04 | 12.3 / 6.2 | 0 |
| Linux arm64 desktop / headless | ubuntu-24.04-arm | 11.8 / 5.8 | 0 |
| macOS arm64 desktop / headless | macos-15 | 17.7 / 10.4 | 0 |
| macOS x86_64 desktop / headless, stable | blacksmith-6vcpu-macos-15 | ~4.43 / 3.33 | 7.77 / 155.33 |
| Windows arm64 desktop | windows-2025 | pending cross-build | 0 |
| macOS x86_64 desktop / headless, nightly | macos-15 | pending cross-build | 0 |
| Windows x86_64 desktop, nightly | windows-2025 | pending ReFS run | 0 |
| Windows x86_64 desktop, stable | blacksmith-8vcpu-windows-2025 | ~7.40 | 7.40 / 59.20 |

At $0.004 per two-vCPU Linux minute, macOS at $0.08 counts 20× and Windows at $0.032 counts 8×. Each stable run costs an estimated 15.17 raw or 214.53 normalized minutes (~$0.86). Twenty-five nightlies per month use zero Blacksmith minutes, saving about 5,363 normalized minutes. With three stable runs, monthly use is about 45.5 raw or 644 normalized minutes ($2.57). The 3,000-minute allowance covers about 13 stable runs before rounding, retries or other projects. Check the Blacksmith usage dashboard before extra previews.

Once all builds and installer tests pass, each platform downloads its own unsigned binaries, restores executable permissions on Unix, signs when enabled and archives them. Linux smoke tests both archives on Debian 12 and Ubuntu 22.04. The APK is included when signing credentials are available for publication. Packaging verifies the archives, [release notes](release.md), manifests and checksums before tag publication. Dry runs stop at the release artifact.

### CI journeys

[Journeys](../.github/workflows/journeys.yml) run on all non-PR events. For PRs, the [selector](../scripts/ci_tests.py) follows declared dependencies of desktop and headless. It ignores reviewed Markdown and native-only paths. The acceptance map used in preflight, fixtures, assets, build and workflow inputs, journey tooling and unknown paths keep journeys enabled.

The [shared builder](../.github/actions/journey-build/action.yml) compiles both executables together against glibc 2.31. CI publishes one same-run artifact for the boundary check and all rotations. Standalone dispatch or a selection without the boundary build creates its own artifact. Fork PRs use hosted Ubuntu. Distribution still uses independent clean builds. The Debian builder and Cargo dependencies have separate caches. Hosted jobs cache apt downloads and the three Docker base images by resolved digest. Only main writes caches.

Each hosted container job runs J01, J01b and J02 through J10 in order, with one of c1, c2 and c3 as coordinator. Isolated runners keep the Docker networks, fault injection, SSH and round state separate. Each runs [ci-container-host](../.agents/skills/multidevice-test/scripts/ci-container-host) and [ci-journeys](../.agents/skills/multidevice-test/scripts/ci-journeys) in strict mode with seed `20261215`, local files and no provider or Tailscale credentials. Locally, omit `MDT_COORDINATOR` to run all three rotations with prebuilt binaries, Docker and SSH access.

[PR run 49989521234](https://github.com/orbister/orbist/actions/runs/49989521234) spent 282 seconds building and 258 seconds running three rotations. Its logs only report the whole round. Each new job logs elapsed time by journey. The warm estimates above allow for repeated host setup and artifact transfer. The build and longest dependent job add together for an estimated 4–6 minutes before queueing. Confirm on hosted runners.

The separate desktop walk compares J12 states under Xvfb and Mesa software Vulkan. A fixture fails when more than 1% of pixels differ by more than 24 in any channel. Failed jobs upload evidence. To record new J12 fixtures after an intended UI change, download the desktop-walk artifact into `crates/desktop/tests/fixtures/j12` or set `ORBIST_UPDATE_J12=1` under the same driver.

## Desktop

`cargo run -p orbist-desktop` opens the native shell over fixture data.
Use `cargo xtask snapshot [STATE ...]` for focused iteration. Before UI handoff, capture full evidence with `cargo xtask snapshot`, which renders every state in [visual-states.toml](../design/gpui-redesign/visual-states.toml) offscreen to `target/visual/<state>.png` and its canvas boards to `<state>.reference.png`.
It needs a GPU adapter and Chromium; set `CHROMIUM` to use another browser binary.

### Live testing with dev-watch

On Linux (kernel 5.3+, Python 3.9+), run `scripts/dev-watch -- --debug` to build and launch immediately, then rebuild after saves under `crates/`, `src/` or either root Cargo file. The default incremental dev build **replaces your installed `~/.local/bin/orbist`**. Use `--prefix DIR` for a custom installer prefix or `--release` for optimized builds. Put watcher options before `--`.

The watcher reuses the running desktop's arguments unless you supply new ones. Run with the same data directory settings as your desktop. The desktop restarts its own local service on the first build and after changes outside `crates/desktop/`. Independent headless services stay running. Failed builds leave the app running. Ctrl+C stops watching and leaves the last build installed and running.

### Personal cloud

The desktop reads the optional cloud view from the local service. An older home can omit this view. The default service starts on Local without account credentials. A host with configured providers can call [`start_with_cloud`](../crates/headless/src/lib.rs) and supply a factory that opens [`CloudRuntime`](../crates/headless/src/service/cloud.rs) for its state directory. Supply only resources authorized for that workspace. Reopen durable stores on restart and keep unlocked proof material in the host process. Unconfigured services refuse operations that need external authorization.

For a two-computer fleet with an independent Orbist Managed witness, use `--witness orbist-managed-witness=127.0.0.1:0` on the home and `--peer orbist-managed-witness=127.0.0.1:0` on the standby. The [reserved peer](../crates/headless/src/run.rs) uses the provider instead of dialing the placeholder address. On both machines provision private files (mode 0600 on Unix) in `STATE/witness/`. Set `config` to `{"endpoint":"https://cloud.example","workspace":"example","data_voters":["home","standby"]}` with the same voter order as the fleet, `session` to a scoped bearer token and `ballot-key` to a shared random secret of at least 32 bytes unique to this workspace. Keep the secret out of logs and command arguments.

The [managed endpoint](../crates/cloud/src/remote.rs) accepts `POST /v1/workspaces/{workspace}/witness/vote` with a base64 signed `ballot` and returns a base64 signed `vote`. Authenticate the session, check workspace scope and use its provisioned key with [WitnessBook](../crates/cloud/src/witness.rs). Generation zero reads the promise without voting. The durable vote contains only voter identities, generation and watermark. Provider deployment and Cloudflare and Docker adapters remain separate.

#### Sign-in setup

For optional sign-in, Orbist releases include registered GitHub and Google OAuth apps. Both are native clients using PKCE and a loopback redirect. Anyone can extract the embedded client secrets from a binary. **These secrets are not confidential.**

To supply your own app, register a [GitHub OAuth app](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps#loopback-redirect-urls) with callback `http://127.0.0.1/callback` or a [Google Desktop app](https://developers.google.com/identity/protocols/oauth2/native-app). Choose how to configure the coordinator.

- **Source build** — Set both `ORBIST_GITHUB_CLIENT_ID` and `ORBIST_GITHUB_CLIENT_SECRET`, or both `ORBIST_GOOGLE_CLIENT_ID` and `ORBIST_GOOGLE_CLIENT_SECRET`, in the build environment. An incomplete or blank pair disables that app. Unset the build variables before launching Orbist to use the embedded pair.
- **Runtime override** — Set `ORBIST_GITHUB_CLIENT_ID` or `ORBIST_GOOGLE_CLIENT_ID` in the coordinator environment and restart it. Pipe the matching secret from a secret manager into `orbist --headless oidc-secret github` or `orbist --headless oidc-secret google`. Use `--state PATH` for a non-default coordinator and `--remove` to delete the secret. A runtime ID uses only the [device vault](adr/0013-credential-custody.md) secret, even when the ID matches the built-in app. You can update the secret while the coordinator runs.

The local coordinator opens the system browser and receives the authorization code at an ephemeral loopback port. The Google ID token comes directly from Google's fixed HTTPS token endpoint with redirects disabled, using [OIDC code-flow TLS validation](https://openid.net/specs/openid-connect-core-1_0.html#IDTokenValidation). Sign out clears the local identity and locked list. The default coordinator has no discovery directory and returns an empty list. [Live desktop tests](../crates/desktop/tests/live_cloud.rs) supply fake provider and directory endpoints to an embedded home. The four visual states are `sign-in`, `settings-personal-cloud`, `settings-device-health` and `card-machine-setup`.

#### Provider setup

On the coordinator, create `personal-cloud/<name>/` under the state directory selected by `--state PATH`. By default Orbist uses `$XDG_STATE_HOME/orbist/coordinator` if set, then `$HOME/.local/state/orbist/coordinator` (usual on Linux and macOS), then `%LOCALAPPDATA%\orbist\coordinator` on Windows. Restrict access to the owner. On Unix use mode `0700` for directories and `0600` for files.

Create a separate plain text file for each value. Every provider needs `instance` (stable positive decimal ID), `token` (independent service bearer or approved Managed session) and `store-key` (32 random bytes encoded as 64 hex digits). Keep the key off the server and preserve it and the instance ID across upgrades.

- **Managed** — In `personal-cloud/managed/`, add `endpoint` with the HTTPS origin. Obtain the session from the operator for the approved account and device.
- **Cloudflare** — In `personal-cloud/cloudflare/`, add `account` (account ID), `api-token` (Workers Scripts Edit and D1 Edit) and `scopes` (JSON array `["Worker","D1"]`). SQLite Durable Objects also require `"SqliteObject"` in `scopes` and an empty `sqlite-object` file.
- **Docker** — In `personal-cloud/docker/`, add `endpoint` (absolute Docker Engine Unix socket path) and `port` (free loopback port). Build the image with `docker build -t orbist-store:1 crates/cloud/docker`.

Restart Orbist on the coordinator after adding or changing files. Check **Settings → Devices → Personal cloud** for remaining missing files or a connection error. See the [provisioning contract](adr/0010-personal-cloud.md#production-provisioning-and-sealed-store-contract-137) for permissions, optional storage and upgrades.

## Agent launches in tests

Agent programs resolve through [`Programs`](../crates/engine/src/execution/programs.rs).
Only the `orbist` and `orbist-headless` binaries search the computer's `PATH`; a test binary gets nothing from `Programs::installed()`.
Tests use `Programs::confined`, which takes a folder inside the temporary directory and fails on any program that resolves outside it ([refusal tests](../crates/engine/tests/r01_drivers.rs)).
There are no live-account agent tests.

## Checks by [acceptance case](acceptance.md)

Count a capability as covered only when at least one linked test drives the production implementation reachable from a fresh install through the desktop, mobile app or CLI. Label tests using recorded or fake adapters as supporting evidence only.

- **I01, I08, R01** — Replay [task key fixtures](../parity/README.md) with `cargo test -p orbist-domain --test split_task_key_oracle_replay`. Session recovery, store migrations and adapter binding still need live journeys.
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
