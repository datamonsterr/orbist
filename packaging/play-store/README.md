# Orbist for Android

The [mobile workflow](../../.github/workflows/mobile-release.yml) reserves `dev.orbist.android`. No Android app ships yet. Dispatch with `platform=android` and `dry_run=true` to list missing files and secrets and preview notes. This checks presence only. Real runs block all selected uploads on missing prerequisites.

## Signing and upload

Create the app in Play Console, enroll in Play App Signing and upload the first signed bundle manually to initialize the listing. Enable the Google Play Android Developer API and grant the service account access to this app for testing releases, production releases and listing management.

Commit the executable `android/gradlew` wrapper and project with a JDK 17 compatible `:app` module, application ID `dev.orbist.android`, and `android/Gemfile` with `gem "fastlane"` plus its Ruby 3.3 lockfile. Match `versionName` to the release and increment `versionCode` for every upload.

Set repository Actions secrets on trusted release refs. Encode each file with `base64 < file | tr -d '\n'`.

| Secret | Value |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | Base64 of the JKS holding the registered upload key |
| `ANDROID_KEYSTORE_PASSWORD` | Plain keystore password |
| `ANDROID_KEY_ALIAS` | Upload key alias |
| `ANDROID_KEY_PASSWORD` | Plain upload key password |
| `GOOGLE_PLAY_JSON_BASE64` | Base64 of the Play service account JSON key |

Configure the release build type to use a Gradle signing config reading `storeFile` from `file(System.getenv("ANDROID_KEYSTORE_PATH"))` and `storePassword`, `keyAlias`, `keyPassword` from the corresponding environment variables above. CI decodes the JKS to this temporary path. From `android/`, `./gradlew --no-daemon :app:bundleRelease` must create `app/build/outputs/bundle/release/app-release.aab`.

Tags `mobile-vX.Y.Z` select both apps and internal testing. Manual `internal` and `testflight` target Play internal testing, `beta` targets beta and `production` targets production. Configure testers in Play Console. `bundle exec fastlane supply` uploads the bundle and changelog with release status `completed`. Production also uploads the listing and images and requests a full rollout subject to Play review.

## Listing and notes

Paths relative to this directory follow [Fastlane supply](https://docs.fastlane.tools/actions/supply/). Repeat `en-US` for translations.

```text
metadata/en-US/
  title.txt
  short_description.txt
  full_description.txt
  video.txt
  changelogs/default.txt
  images/
    icon.png
    featureGraphic.png
    phoneScreenshots/01.png
    sevenInchScreenshots/01.png
    tenInchScreenshots/01.png
```

Use a 512 × 512 px icon and 1024 × 500 px feature graphic. Supply at least two screenshots overall, up to eight per device type. Use numbered opaque PNGs at 1080 × 1920 px for phones and 1920 × 1080 px for tablets. See [Play asset requirements](https://support.google.com/googleplay/android-developer/answer/9866151).

Edit [shared changes](../../release-notes/changes/). Preflight captures stdout from `python3 scripts/release-notes.py store-notes --max-chars 500`, adding `--version vX.Y.Z` for mobile tags. Branch dispatch uses unpublished entries. CI writes that text to `metadata/en-US/changelogs/default.txt`. Leave it uncommitted and omit `changelogs/<versionCode>.txt` in this locale because supply prefers version-specific files.
