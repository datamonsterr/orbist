# Orbist mobile

Start with the local sample on the join screen. Explore tasks and cards without a computer, credentials or live work. The [SwiftUI app](../ios/Infinitary/InfinitaryApp) targets iPhone and iPad on iOS 18+. The [Kotlin/Compose app](../android/app/src/main/kotlin/com/orbist/app) targets Android 10+ (API 29). Both native source trees are imported. Live [I07](product.md#i07) journeys still require a compatible Rust coordinator.

Phones are remote views. The coordinator owns work, placement, consent and recovery. The [reserved IDs](../packaging/release-identity.json) are `dev.orbist.ios` and `dev.orbist.android`. Both apps use `orbist://join` and Bonjour service `_orbist._tcp`. Keep the Xcode project and scheme `Infinitary`, internal module names and `inf:` wire operations for compatibility. The [pinned inventory](infinitary-coverage.md) specifies protocol 16.0.0 and view floor 15.

## Run the sample

Use the toolchains below and start at the repository root. Neither app needs the upstream test harness. On a fresh install, choose **Look around a sample** and answer a card.

- iOS 18+ simulator — Open `ios/Infinitary/Infinitary.xcodeproj` in Xcode, select the `Infinitary` scheme and an iPhone simulator, then press ⌘R. See the [iOS build notes](../ios/README.md) for tests and archives.
- Android 10+ — Connect one authorized device or start one emulator. With platform-tools on PATH, run `(cd android && ./gradlew :app:installDebug) && adb shell am start -n dev.orbist.android/com.orbist.app.MainActivity`.

## Privacy

Sample data stays local. Pairing establishes device identity using iOS Keychain or Android Keystore. A discovered address or tailnet membership alone grants no access. A connected view can receive private conversations, tasks, files and card contents and send messages, attachments and decisions to the selected coordinator. Review the destination and scope before granting access. Revoke a lost phone at the coordinator. Forgetting a computer locally cannot revoke access remotely.

Keep external Infinitary services and push disabled by default. Retained FCM and APNs code requires an Orbist-controlled relay, notification permissions, platform entitlements and independent Firebase/APNs configuration. No production service setup, credentials or public distribution are provided. Download and privacy links point to private repository placeholders accessible only to collaborators. Keep keys, pairing codes, real transcripts and personal data out of fixtures, logs and artifacts.

## Verification

Run [`python3 scripts/check-mobile`](../scripts/check-mobile) from the root for offline contract, bundle, fixture, identity and service checks. These checks compare selected generated values and files. They cannot establish runtime parity.

- [iOS CI](../.github/workflows/mobile-ios.yml) uses the `xcode-27` runner with macOS 27, Xcode 27.1 and Go 1.27.4. Run `swift test --package-path ios/Infinitary/InfinitaryKit` for [trust](../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/TrustTests.swift) and [takeover](../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/PhoneTakeOverTests.swift). Follow the workflow for the unsigned Release device build with embedded Tailscale. The [sample UI test](../ios/Infinitary/InfinitaryUITests/PhoneJourney+Sample.swift) and other `PHONE_TEST_HOME` journeys rely on the upstream desktop test server and keyboard harness, absent here.
- [Android CI](../.github/workflows/mobile-android.yml) uses JDK 21, Go from [go.mod](../android/tailscale/go.mod), SDK platform `android-37.2` and the NDK reported by `scripts/build-android-tailscale.sh --print-ndk-version`. Run `cd android && ./gradlew :kit:test :app:testDebugUnitTest :app:assembleDebug` for JVM and Robolectric tests including [trust](../android/kit/src/test/kotlin/com/orbist/kit/TrustTest.kt) and [takeover](../android/kit/src/test/kotlin/com/orbist/kit/PhoneTakeOverTest.kt), plus a debug APK. Run the [sample journey](../android/app/src/androidTest/kotlin/com/orbist/app/journeys/SampleJourney.kt) on a fresh emulator with a hardware keyboard.

On both clients, verify sample isolation, then pair and reject a mismatched identity. Switch Global → project A → project B and back. Check conversation, drafts and decision scope. Revoke access offline and verify queued actions fail on reconnect. Against an older peer, explain unsupported capabilities and suppress those calls. Interrupt a reply during [failover](product.md#n05), reject stale authority and verify [one durable effect](product.md#n06). Record platform, build, peer version and results against the [acceptance map](acceptance.md). Native builds and imported tests alone leave these journeys open.

### Private artifacts

PRs and main pushes run only the workflows whose paths match, including shared iOS fixtures and message catalogs for Android. Manual runs and matching platform tags also upload private Actions artifacts. The `ios-v*` and `android-v*` build jobs never publish releases or submit to stores.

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
