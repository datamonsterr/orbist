# Orbist for iOS

The [mobile workflow](../../.github/workflows/mobile-release.yml) reserves `dev.orbist.ios`. No iOS app ships yet. Dispatch with `platform=ios` and `dry_run=true` to list missing files and secrets and preview notes. This checks presence only. Real runs block all selected uploads on missing prerequisites.

## Signing and upload

Register the bundle ID and create the App Store Connect record. Commit `ios/Orbist.xcodeproj`, a shared `Orbist` scheme, and `ios/Gemfile` with `gem "fastlane"` plus its Ruby 3.3 lockfile. Set Release manual signing to the Apple Developer team, Apple Distribution identity and exact provisioning profile name. Set marketing version to match the release and increment build number before each upload.

Set repository Actions secrets on trusted release refs. Encode each binary or JSON file with `base64 < file | tr -d '\n'`.

| Secret | Value |
| --- | --- |
| `IOS_CERTIFICATE_BASE64` | Base64 of an exported Apple Distribution .p12 including its private key |
| `IOS_CERTIFICATE_PASSWORD` | Plain .p12 export password |
| `IOS_PROFILE_BASE64` | Base64 of the matching App Store distribution .mobileprovision for `dev.orbist.ios` |
| `APP_STORE_CONNECT_API_KEY_BASE64` | Base64 of [Fastlane API key JSON](https://docs.fastlane.tools/app-store-connect-api/) containing `key_id`, `issuer_id`, and `key` (entire .p8 PEM string with JSON-escaped newlines). Use an App Manager team key. |

The hosted macOS runner imports the certificate into a temporary keychain, installs the profile, then runs `bundle exec fastlane gym` to export `ios/Orbist.ipa`. Tags `mobile-vX.Y.Z` select both apps and internal testing. Manual `internal`, `testflight` and `beta` use `pilot upload` for TestFlight. Configure automatic internal tester access in App Store Connect. Manual `production` runs `deliver --submit_for_review`. Complete review contact, privacy, age rating, encryption and release settings in App Store Connect first.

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

Edit [shared changes](../../release-notes/changes/). Preflight captures stdout from `python3 scripts/release-notes.py store-notes --max-chars 500`, adding `--version vX.Y.Z` for mobile tags. Branch dispatch uses unpublished entries. TestFlight receives this text as `PILOT_CHANGELOG`. Production writes it to `metadata/en-US/release_notes.txt` on the runner. Leave that generated file uncommitted.
