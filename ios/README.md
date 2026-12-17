# Orbist for iOS

Use Xcode 27.1 on macOS 27 with an iOS 18+ simulator. The package uses Swift tools 6.1 and targets macOS 15+ for host tests. The project, scheme and Swift modules keep their original names. Run from the repository root in Bash.

```bash
swift test --package-path ios/Infinitary/InfinitaryKit
scripts/test-ios-workspace
project=(-project ios/Infinitary/Infinitary.xcodeproj -scheme Infinitary)
xcodebuild "${project[@]}" -configuration Debug \
  -xcconfig ios/Infinitary/SimulatorTests.xcconfig \
  -destination "platform=iOS Simulator,id=$SIMULATOR_UDID" \
  -only-testing:InfinitaryTests/PhoneColorThemeTests test
xcodebuild "${project[@]}" -configuration Release \
  -destination generic/platform=iOS -archivePath "$PWD/Orbist.xcarchive" \
  CODE_SIGNING_ALLOWED=NO archive
```

Set `SIMULATOR_UDID` to a fresh iPhone simulator. [The workspace runner](../scripts/test-ios-workspace) checks Conversation, cards and draft isolation in the local sample. It can select an available iPhone automatically if you omit the variable. The color test below it needs the variable set. Integration tests and UI journeys using `PHONE_TEST_HOME` require the disposable desktop test server and keyboard harness from the pinned source. The archived TypeScript generator inputs in `CardRuntime` and `SettingsRuntime` reference upstream desktop sources outside this tree. Xcode bundles the generated JavaScript directly.

For embedded Tailscale, run `bash scripts/build-phone-tailscale.sh --target ios --out "$PWD/ts"` with Go installed and add these arguments to the archive command.

```bash
SWIFT_ACTIVE_COMPILATION_CONDITIONS='$(inherited) INFINITARY_LIBTAILSCALE' \
LIBRARY_SEARCH_PATHS="\$(inherited) \"$PWD/ts\"" \
OTHER_LDFLAGS='$(inherited) -ltailscale_ios -lresolv'
```

Signing defaults to off. For a signed archive, pass `CODE_SIGNING_ALLOWED=YES DEVELOPMENT_TEAM="$TEAM_ID"` with a team provisioned for `dev.orbist.ios`, its `.widget` and `.notifications` extensions and the shared Keychain groups in their entitlements. Device builds use the provisioning prefix. The simulator test configuration embeds disposable identifiers.

Production push stays off while `PhoneContract.pushRelay` uses the reserved .invalid domain. To deploy push, configure the Orbist HTTPS relay, enable Push Notifications on the app ID, add the corresponding `aps-environment` entitlement to the app and provision it. Isolated simulator push tests use their supplied relay.
