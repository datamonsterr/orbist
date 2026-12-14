# Orbist for iOS

The [mobile release workflow](../../.github/workflows/mobile-release.yml) targets `dev.orbist.ios`. Dispatch with `platform=ios` and `dry_run=true` to list missing files and secrets and preview notes. This checks presence only. Real runs block all selected uploads on missing prerequisites. See [release guidance](../../docs/release.md) for versions and build numbers.

## Signing and upload

Register the bundle ID and create the App Store Connect record. Commit `ios/Orbist.xcodeproj`, a shared `Orbist` scheme, and `ios/Gemfile` with `gem "fastlane"` plus its Ruby 3.3 lockfile. Set Release manual signing to the Apple Developer team, Apple Distribution identity and exact provisioning profile name. CI overrides `MARKETING_VERSION` from the tag and `CURRENT_PROJECT_VERSION` with the workflow run number.

Set repository Actions secrets. Upload jobs use the `mobile-release` environment. Uploads run only from a `mobile-vX.Y.Z` tag. Add required reviewers and a tag rule to that environment. Encode each binary or JSON file with `base64 < file | tr -d '\n'`.

| Secret | Value |
| --- | --- |
| `IOS_CERTIFICATE_BASE64` | Base64 of an exported Apple Distribution .p12 including its private key |
| `IOS_CERTIFICATE_PASSWORD` | Plain .p12 export password |
| `IOS_TEAM_ID` | Apple Developer team ID shared by all three profiles |
| `IOS_PROFILE_BASE64` | Base64 of the matching App Store distribution .mobileprovision for `dev.orbist.ios` |
| `IOS_WIDGET_PROFILE_BASE64` | Base64 of the App Store profile for `dev.orbist.ios.widget` |
| `IOS_NOTIFICATIONS_PROFILE_BASE64` | Base64 of the App Store profile for `dev.orbist.ios.notifications` |
| `APP_STORE_CONNECT_API_KEY_BASE64` | Base64 of [Fastlane API key JSON](https://docs.fastlane.tools/app-store-connect-api/) containing `key_id`, `issuer_id`, and `key` (entire .p8 PEM string with JSON-escaped newlines). Use an App Manager team key. |

CI imports the distribution certificate into a temporary keychain and checks each profile against its team and bundle ID. It archives the `Infinitary` scheme in `ios/Infinitary/Infinitary.xcodeproj` with `CODE_SIGNING_ALLOWED=YES`, `DEVELOPMENT_TEAM` from `IOS_TEAM_ID` and manual per-target profiles. Xcode exports `Orbist.ipa` using the same profiles.

Dry runs work on any branch. Live test runs require `main` or a `mobile-vX.Y.Z` tag. Tag pushes select both apps and internal testing. Production requires dispatch on that tag for pinned notes and version. Manual `internal`, `testflight` and `beta` use `pilot upload` for TestFlight. Configure automatic internal tester access in App Store Connect. Manual `production` runs `deliver --submit_for_review`. Complete review contact, privacy, age rating, encryption and release settings in App Store Connect first.

## Listing and notes

Paths relative to this directory follow [Fastlane deliver](https://docs.fastlane.tools/actions/deliver/). Repeat locale directories for translations.

```text
metadata/
  copyright.txt
  primary_category.txt
  en-US/
    name.txt
    subtitle.txt
    description.txt
    keywords.txt
    promotional_text.txt
    privacy_url.txt
    support_url.txt
    marketing_url.txt
    release_notes.txt
screenshots/
  en-US/
    01-iphone.png
    01-ipad.png
```

Use numbered PNGs, 1–10 per supported display set. Use 1320 × 2868 px for 6.9-inch iPhone and 2064 × 2752 px for 13-inch iPad if supported. Swap dimensions for landscape. See [Apple screenshot specifications](https://developer.apple.com/help/app-store-connect/reference/app-information/screenshot-specifications/).

Edit [shared changes](../../release-notes/changes/). Preflight captures stdout from `python3 scripts/release-notes.py store-notes --max-chars 500`, adding `--version vX.Y.Z` for mobile tags. A branch dry run previews unpublished entries. TestFlight receives this text as `PILOT_CHANGELOG`. Production writes it to `metadata/en-US/release_notes.txt` on the runner. Leave that generated file uncommitted.
