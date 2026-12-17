# Orbist mobile

Start with the local sample on the join screen. Explore tasks and cards without a computer, credentials or live work. The [SwiftUI app](../ios/Infinitary/InfinitaryApp) targets iPhone and iPad on iOS 18+. The [Kotlin/Compose app](../android/app/src/main/kotlin/com/orbist/app) targets Android 10+ (API 29). Try a live conversation with a person using the [Unix companion](#pair-with-a-computer). Use the [coordinator](#join-the-coordinator) for real work. Full [I07](product.md#i07) device journeys remain open.

Phones are remote views. The coordinator owns work, placement, consent and recovery. The [reserved IDs](../packaging/release-identity.json) are `dev.orbist.ios` and `dev.orbist.android`. Both apps use `orbist://join` and Bonjour service `_orbist._tcp`. Keep the Xcode project and scheme `Infinitary`, internal module names and `inf:` wire operations for compatibility. The [pinned inventory](infinitary-coverage.md) specifies protocol 16.0.0 and view floor 15.

## Run the sample

Use the toolchains below and start at the repository root. Neither app needs the upstream test harness. On a fresh install, choose **Look around a sample** and answer a card.

- iOS 18+ simulator — Open `ios/Infinitary/Infinitary.xcodeproj` in Xcode, select the `Infinitary` scheme and an iPhone simulator, then press ⌘R. See the [iOS build notes](../ios/README.md) for tests and archives.
- Android 10+ — Connect one authorized device or start one emulator. With platform-tools on PATH, run `(cd android && ./gradlew :app:installDebug) && adb shell am start -n dev.orbist.android/com.orbist.app.MainActivity`.

## Join the coordinator

In Devices, choose **Add a phone**. Scan the invitation once or paste its link, check the computer and confirm. A coordinator invitation lasts ten minutes or one use. Revoke cancels unused invitations. Remove a paired phone to end its access. Nearby discovery alone grants no access.

The coordinator and Unix companion share [TLS, pairing and WebSocket handling](../crates/mobile/src/transport.rs). The coordinator uses [its own tasks, cards and write limits](adr/0007-phone-wire-and-trust.md). The companion below keeps its own board and five-minute invitation. Use it to practice with a person without starting real work.

## Pair with a computer

Install the app first. A store QR code opens an install link and grants no access. The [Rust companion](../crates/mobile) creates a private invitation to join one computer. All paired phones share its conversation and cards. A person at the terminal replies. The companion runs no AI agents.

1. On Unix, replace the example IP with the computer’s private LAN or tailnet address reachable from the phone. From the repository root run `cargo run -p orbist-mobile -- --bind 192.168.1.20:8443`. Without `--bind` the companion listens only on loopback.
2. Type `pair` in that terminal. On the app’s join screen, scan the QR once, check the address and confirm. The invitation expires after five minutes or one use. Another `pair` replaces it.
3. Send a text from the phone. Type `reply Looks good` to answer the latest message. Try `question Ship now?` or `note Review the summary`. Answer the question or annotate the note on the phone. Type `history` to review responses.
4. To revoke access, type `list`, then `remove ID` with the phone’s ID. This disconnects the phone. Type `quit` to stop the companion.

For a terminal without QR display, append `--link-file PATH` to the startup command. Choose a new file in a private directory. Paste the single-use `orbist://join` link into the app, confirm the computer and delete the file. Skip `pair` because it would replace the link.

## Pick up work on your phone

Use **Filter** to choose a paired computer and a project. **All projects** combines conversations on the selected computer. Sending from there starts a Global ask. To give work to one project, pick it before you write. Switching computers, projects or tabs keeps text and photos with the original draft. Closing the app can clear unsent drafts.

Open **Conversation** beside the message box, even before the first send. **Everything** searches the rounds loaded on the phone. Choose **Load earlier** to include older rounds, then clear the search to see them all. In **Cards**, pick a waiting question to open it on Home. Recording an answer never grants permission to run a command.

In **Tasks**, search for the title and open the record. Read the original request in **Info** and check progress in **Crewmate**. On a supported coordinator, send text with **Steer** or choose **Stop** while work is running. For interrupted work, check **Info** for **Continue**.

### When the computer is out of reach

With full access to a supported coordinator, choose **Queue** to send your words later. Photos stay in the draft. Only an explicit tap queues text. Keep the app open or return to it when the computer is reachable. The phone checks the connection, access and destination again before sending.

Open **Conversation → Everything** to check pending requests. The phone sends queued requests in order. If the connection dropped before confirmation, the computer might already have started the task. That request waits for you to choose **Retry**, which reuses the original request key. Other queued requests can still go through.

For a refused request, check the reason and use **Copy to draft** to recover the text. Check the destination before sending a new request. **Discard** removes a local entry and cannot cancel work already running. If the computer changes your access to read-only, the phone stops trying to send the old requests, even if you regain write access later.

If the computer removed your project, find the refused request under **All projects**. **Copy to draft** appends the words to the All projects draft and keeps any text and photos already there. Nothing is sent. Once you have write access, sending from All projects goes to Global.

If the computer’s identity changes, the phone stops sending those requests, even after the original computer reconnects. Check the computer and recover any text you need before pairing again. Use **Add a phone** for a new invitation. Removing the phone or pairing again clears the old connection’s local history and pending requests. A computer that lacks queue support, including the standalone companion, still accepts ordinary online messages.

## Privacy

Sample data stays local. Pairing uses iOS Keychain or Android Keystore for device identity. Discovery and tailnet membership alone grant no access. Protect the companion’s state directory (default `~/.orbist-mobile`), terminal output and invitations. Forgetting a computer on the phone cannot revoke access remotely. Review the destination and grants before sharing private content or decisions.

In Settings, opt in to generic new-card alerts for the connected computer. Allow system notifications to see them outside the app while the connection lasts. Alerts stop when the OS suspends the app. No push relay is deployed. Background pushes require an Orbist relay, separate APNs or Firebase credentials, platform permissions and entitlements. Keep external Infinitary services disabled. Download and privacy links point to private repository placeholders. Keep keys, pairing codes, real transcripts and personal data out of fixtures, logs and artifacts.

## Standalone phone host

Keep one `Host` per state directory and run `serve` on Tokio. Append-only history keeps each round’s index stable across pages and restarts. Limit request nesting so the history and thread envelopes fit when reloading saved data.

Native clients use self-signed P-256 identities and TLS 1.3. Select `ring` explicitly because another workspace member may enable a second provider. TLS verifies possession of the private key. Check the verified public key (SPKI) against current grants on every request. URLSession can reuse the authenticated preflight socket for the one-use POST, so apply one timeout across both requests.

## Verification

On an Android 15 AOSP x86_64 emulator (WebView 124, 360 dp, portrait and landscape), we scanned the Rust companion’s terminal QR once with the emulated camera, confirmed the computer, sent a text and received a live human reply. We pointed to a note paragraph, sent a note-only annotation and marked the note done. After opting into system alerts, we tapped a generic alert, opened the correct question and answered **Yes** in landscape. Revocation disconnected the phone. Physical phones and Xcode UI remain unverified.

Run [`python3 scripts/check-mobile`](../scripts/check-mobile) from the root for offline contract, bundle, fixture, identity and service checks. The frame bridge CSP regression check requires Node to verify script hashes. They cannot establish runtime parity.

On Unix, run `cargo test -p orbist-headless --test phone` for the [coordinator join and replay test](../crates/headless/tests/phone.rs) and `cargo test -p orbist-mobile` for [pairing, message and card handling, revocation and restart](../crates/mobile/src/tests.rs). Run [`scripts/test-phone`](../scripts/test-phone) for Android and [`scripts/test-ios-phone`](../scripts/test-ios-phone) on macOS for iOS. Use these host tests to check client code against the companion. Camera scanning, layout and notification delivery need separate device checks.

For fast real-device automation, manual QA control and screenshot analysis on Android (Redmi Note 14 via USB or Tailscale/Wi-Fi ADB) and future iOS devices (via `agent-device` + CoreDevice/Xcode on macOS), see the [`mobile-test` skill](../.agents/skills/mobile-test/SKILL.md): check readiness with `.agents/skills/mobile-test/scripts/doctor`, configure devices with `setup-device`, run journeys `M01`–`M07` with `run` (saving per-step PNGs, UI snapshots, `report.md` and `index.html` under `.agents/skills/mobile-test/state/runs/<ts>/`), and diff runs with `analyze`.

- [iOS CI](../.github/workflows/mobile-ios.yml) uses the `xcode-27` runner with macOS 27, Xcode 27.1 and Go 1.27.4. Run `swift test --package-path ios/Infinitary/InfinitaryKit` for [trust](../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/TrustTests.swift) and [takeover](../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/PhoneTakeOverTests.swift). Follow the workflow for the unsigned Release device build with embedded Tailscale. The [sample UI test](../ios/Infinitary/InfinitaryUITests/PhoneJourney+Sample.swift) and other `PHONE_TEST_HOME` journeys rely on the upstream desktop test server and keyboard harness, absent here.
- [Android CI](../.github/workflows/mobile-android.yml) uses JDK 21, Go from [go.mod](../android/tailscale/go.mod), SDK platform `android-37.2` and the NDK reported by `scripts/build-android-tailscale.sh --print-ndk-version`. Run `cd android && ./gradlew :kit:test :app:testDebugUnitTest :app:assembleDebug` for JVM and Robolectric tests including [trust](../android/kit/src/test/kotlin/com/orbist/kit/TrustTest.kt) and [takeover](../android/kit/src/test/kotlin/com/orbist/kit/PhoneTakeOverTest.kt), plus a debug APK. Run the [sample journey](../android/app/src/androidTest/kotlin/com/orbist/app/journeys/SampleJourney.kt) on a fresh emulator with a hardware keyboard.

Connected alert tests cover [Swift](../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/LiveCardAlertTests.swift) and [Kotlin](../android/app/src/test/kotlin/com/orbist/app/LiveCardAlertsTest.kt). See also [iOS sample replies](../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/PhoneSampleTests.swift), [Android annotations](../android/app/src/test/kotlin/com/orbist/app/CardNotesTest.kt) and [Android screen tests](../android/app/src/test/kotlin/com/orbist/app/PhoneScreensTest.kt).

### Workspace journeys

The [Android](../android/app/src/androidTest/kotlin/com/orbist/app/journeys/ConversationSampleJourney.kt) and [iOS](../ios/Infinitary/InfinitaryUITests/ConversationSampleTests.swift) sample scenarios use the app's own data. They open Conversation before the first send, follow a waiting question back to Home, filter the loaded rounds and restore separate project drafts. Neither needs `PHONE_TEST_HOME`. On Android enable the software keyboard to exercise sending while the keyboard is up.

On macOS, run [`scripts/test-ios-workspace`](../scripts/test-ios-workspace) with Xcode 27.1 and a fresh iPhone simulator. Set `SIMULATOR_UDID` to pick one explicitly. The runner requires all four tests to pass, including project search in landscape at the largest standard text size. The iOS pull request workflow runs the same command after its host tests.

To check the Swift client against the coordinator on macOS, build `cargo build --locked -p orbist-headless` and run [`scripts/test-ios-coordinator`](../scripts/test-ios-coordinator). Set `ORBIST_HEADLESS` if the binary is outside the debug target directory. The runner pairs a temporary phone on loopback and requires [the workspace test](../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/OrbistWorkspaceHostTests.swift) to pass. A plain `swift test` skips this case without the runner’s private invitation.

For Android, use a fresh disposable emulator in English. Set `ANDROID_SERIAL` to its explicit `emulator-<number>` serial. The final command **clears Orbist's app data on that emulator**. Run these commands from the repository root, using the [local build limiter](development.md#development-setup) where installed.

```bash
cargo build --locked -p orbist-headless
android/gradlew -p android :app:assembleDebug :app:assembleDebugAndroidTest
adb -s "${ANDROID_SERIAL:?}" install -r -t android/app/build/outputs/apk/debug/app-debug.apk
adb -s "$ANDROID_SERIAL" install -r -t android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
adb -s "$ANDROID_SERIAL" shell am instrument -w \
  -e class com.orbist.app.journeys.ConversationSampleJourney \
  dev.orbist.android.test/androidx.test.runner.AndroidJUnitRunner
scripts/test-android-workspace --serial "$ANDROID_SERIAL" --disposable-phone
```

The [live Android journey](../scripts/test-android-workspace) starts a private coordinator on loopback. It pairs, selects an empty project, sends a message, searches, disconnects and queues text. After the phone process restarts offline, the saved round and pending entry should appear only in the original project. Across three reconnects the coordinator must receive each ask once and the ordinary draft must stay unsent.

The journey steers, stops and continues a confined test program. It then queues another ask, closes the app and revokes the phone. The phone must return to Join. Even after a fresh pairing to the same computer, the revoked ask must never arrive. A final online revocation checks that an open session also loses access. The journey opens invitation links directly, so camera scanning needs a separate check.

For project, pairing and network edge cases, keep the same disposable emulator and installed APK. **Each command clears Orbist’s app data** and starts private coordinators on loopback.

```bash
scripts/test-android-workspace --serial "${ANDROID_SERIAL:?}" --disposable-phone --scenario paging
scripts/test-android-workspace --serial "${ANDROID_SERIAL:?}" --disposable-phone --scenario removed-project
scripts/test-android-workspace --serial "${ANDROID_SERIAL:?}" --disposable-phone --scenario paired-homes
scripts/test-android-workspace --serial "${ANDROID_SERIAL:?}" --disposable-phone --scenario identity-change
scripts/test-android-workspace --serial "${ANDROID_SERIAL:?}" --disposable-phone --scenario slow-read --timeout 120
```

- **Paging** starts with 32 asks in one project and a similar search result in a second. The first page should show the most recent asks. A search for the oldest ask must keep its query through **Load earlier**, find just that ask and return to the newest messages on Clear. Sending from **All projects** must reach only Global.
- **Removed project** deletes a queued ask’s project while the app is closed. Reopening must connect, show the refusal under **All projects** and offer no Retry. **Copy to draft** must append the words to the existing draft without sending. Confirming **Discard** must leave that draft intact. A fresh ask to the remaining project must still arrive exactly once.
- **Paired homes** gives two computers matching project names and IDs. Only the selected computer’s messages and draft should appear, even after an update from the other computer. Switching back restores its draft.
- **Identity change** starts a different coordinator at the original address while an ask is pending. The phone must pause sending and offer local recovery. Reconnecting to the original computer allows new asks. The old one must never arrive at either computer.
- **Slow read** sends a large Conversation through a loopback relay at 6 KiB/s. The same connection should finish loading the page despite more than 40 seconds of transfer. When the relay stops passing bytes, the phone should show the last contact time. Once the relay resumes, the phone must reconnect and deliver a new ask exactly once.

For the keyboard check, use a disposable Android 11 or newer emulator set to **720 × 1280 pixels, 320 dpi and 1.35 font scale** in portrait. The runner checks these settings before clearing Orbist. It rotates the phone, uses the on-screen keyboard and restores the original rotation settings on exit. Steer and Stop must each have a 48 dp target above the keyboard. The coordinator must receive the instruction once, stop the task, continue it and stop it again.

```bash
scripts/test-android-workspace --serial "${ANDROID_SERIAL:?}" --disposable-phone --scenario crew-landscape
```

Run `python3 -B -m unittest scripts/android_workspace_tools_test.py` to check relay timing and screen measurements without an emulator.

## Dedicated Android phone

[Android device](../.github/workflows/android-device.yml) runs nightly at 02:23 UTC, manually, on Android or workflow changes pushed to main and on same-repository PRs labelled `device-test`. Create that label and leave the check optional. Review every labelled branch update. Keep `ORBIST_RUNNER_LINUX` on a separate build host or unset it for Ubuntu.

Use an isolated, disposable Linux runner with labels `self-hosted,linux,android-phone`, preferably ephemeral or JIT, running under a dedicated non-root service account. Install Android platform-tools (`adb`) and GNU coreutils. Restrict its [runner group](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/manage-access) to this repository, explicitly allowing public repositories. In Settings → Actions → General enable **Require approval for all outside collaborators**. Never approve fork workflow changes that could target the runner. Labels alone cannot protect a public runner.

Connect one dedicated Android 10+ phone with no personal accounts or secrets. Both packages and their data are removed after each run and logcat is uploaded. Enable Developer options, USB debugging, Stay awake while charging and battery protection around 80–85% where available. Disable the screen lock and enable USB installs if required by the vendor.

Give the service account USB access via a dedicated `android-phone` Unix group. Add the account to it, then put the following in `/etc/udev/rules.d/51-android-phone.rules`, replacing `18d1` with the vendor ID from `lsusb`.

```udev
SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", MODE="0660", GROUP="android-phone"
```

Run `sudo udevadm control --reload-rules`, reconnect USB and restart the service for group membership. As the service user run `adb devices`, authorize its RSA key on the phone and disable animations.

```sh
adb shell settings put global window_animation_scale 0
adb shell settings put global transition_animation_scale 0
adb shell settings put global animator_duration_scale 0
```

For an offline phone run `adb kill-server` then `adb devices` as the same user. Reconnect and reauthorize if needed. Verify setup with a manual workflow run.

## Open journeys

On both platforms, verify sample isolation. Scan once, confirm the computer and reject a reused code or mismatched identity. Exchange messages, answer a question and review an annotated reply after reconnecting. Rotate a narrow phone with the keyboard open and check that the composer and card actions stay reachable. Check alert opt-in, denial and opt-out with a new card. Revoke the phone and try to reconnect.

With a production coordinator, switch Global → project A → project B and back. Check conversation, drafts and decision scope. Revoke access offline and verify queued actions fail on reconnect. Against an older peer, explain unsupported capabilities and suppress those calls. Interrupt a reply during [failover](product.md#n05), reject stale authority and verify [one durable effect](product.md#n06). Record platform, build, peer version and results against the [acceptance map](acceptance.md). Host tests and native builds alone cannot establish takeover, background push or [store delivery](release.md).

### Private artifacts

PRs and main pushes run only the workflows whose paths match, including shared iOS fixtures and message catalogs for Android. For client tests against Rust, both workflows watch `crates/mobile/src/**`, `crates/mobile/Cargo.toml` and `rust-toolchain.toml`. Each also watches its own host test script. Manual runs and matching platform tags also upload private Actions artifacts. The `ios-v*` and `android-v*` build jobs never publish releases or submit to stores.

Tags matching `mobile-vX.Y.Z` start the separate [combined store workflow](../.github/workflows/mobile-release.yml) for `dev.orbist.ios` and `dev.orbist.android`. See the [release guide](release.md) for signing and test tracks.

- `ios-vX.Y.Z` or manual runs produce `orbist-ios-unsigned` containing an unsigned IPA. Device installation requires separate signing and provisioning.
- `android-v*` or manual runs produce an APK and AAB in `orbist-android-unsigned` by default. Only a manual run on main with `sign` enabled can produce `orbist-android-signed`. Before enabling it, restrict the `android-signing` GitHub environment to main, require reviewers and store both secrets only there. Set `ORBIST_UPLOAD_KEYSTORE_BASE64` to the base64-encoded PKCS12 upload keystore with alias `upload` and `ORBIST_UPLOAD_KEY_PASSWORD` to its shared store and key password. Keep the keystore outside Git.

For [Play Store signing](../packaging/play-store/README.md), set `ANDROID_KEYSTORE_PATH` to the decoded JKS path and supply `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`. This path takes precedence over `ORBIST_UPLOAD_KEYSTORE`.

## Parity gaps

The [pinned Android ledger](https://github.com/datamonsterr/infinitary-apps/blob/9a264649d50f83aa83a28be23c86149672cfe161/docs/android.md#the-parity-ledger) leaves 20 journeys open against [iOS](https://github.com/datamonsterr/infinitary-apps/blob/9a264649d50f83aa83a28be23c86149672cfe161/docs/ios.md). Preserve those gaps until verified.

- Cards and focus — `cards-merge`, `cards-revise`, `cards-top-bar`, `project-filter-cards`, `cards-swipe`, `cards-place`, `cards-notes`, `cards-drafts`, `cards-carried`.
- Interaction — `scene-drift`, `keyboard-scrolling`, `keyboard-ways-out`, `talk-tasks`, `talk-compose`, `rest`.
- Platform and recovery — `settings-pages`, `languages`, `fold`, `move-reach`, `weak-link`.

Also verify plan and batch setup cards omitted from `CardQuestionsJourney`, and separately check widget and shortcut coverage. A named upstream journey records test source only.

## Provenance and refresh

The [fork at 9a264649](https://github.com/datamonsterr/infinitary-apps/tree/9a264649d50f83aa83a28be23c86149672cfe161) supplies both apps, tests and generated outputs. Preserve [original notices](../notices), [iOS notices](../ios/Infinitary/InfinitaryApp/Notices) and [Android licenses](../android/app/src/main/assets/licenses). Review [Swift dependencies](../ios/Infinitary/InfinitaryKit/Package.swift), [Swift pins](../ios/Infinitary/InfinitaryKit/Package.resolved), the [Gradle catalog](../android/gradle/libs.versions.toml), [Go checksums](../android/tailscale/go.sum) and both Tailscale builders ([iOS](../scripts/build-phone-tailscale.sh), [Android](../scripts/build-android-tailscale.sh)) together.

Android tests also read the imported [message catalogs](../src/shared/i18n/messages) and [Swift fixtures](../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/Fixtures). Keep [Android kit fixtures](../android/kit/src/test/resources/fixtures) and [app fixtures](../android/app/src/test/resources/fixtures) at the same revision. [Generated files](../.gitattributes) include contract bindings, strings, themes, card and panel bundles, Settings words and scene and conversation data. Xcode bundles generated JavaScript directly. Archived TypeScript in `CardRuntime` and `SettingsRuntime` imports desktop sources absent here. Generated outputs are pinned snapshots from the fork's [generators](https://github.com/datamonsterr/infinitary-apps/tree/9a264649d50f83aa83a28be23c86149672cfe161/scripts).

Set `INFINITARY_DIR` to a checkout containing the pin. Export into a fresh directory with Bash.

```sh
pin=9a264649d50f83aa83a28be23c86149672cfe161
stage=$(mktemp -d)
git -C "$INFINITARY_DIR" archive "$pin" ios android src/shared/i18n/messages \
  scripts/build-{phone,android}-tailscale.sh .gitattributes | tar -x -C "$stage"
```

Compare with the previous pin and apply reviewed changes together. Preserve Orbist package paths, identity, service restrictions, signing defaults and notices. Exclude service configuration and credentials. For regenerated outputs use the fork's generators in a disposable checkout. On a baseline change update pins, regenerate the inventory per its header and review ledger changes. Run offline and native checks and record remaining gaps.
