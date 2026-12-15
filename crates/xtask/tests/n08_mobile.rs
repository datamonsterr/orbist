#![allow(clippy::panic, clippy::unwrap_used)]

use std::{fs, path::Path, process::Command};

const CI: &str = include_str!("../../../.github/workflows/mobile-release.yml");
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn step(name: &str) -> String {
    CI.split_once(&format!("      - name: {name}\n"))
        .unwrap_or_else(|| panic!("Missing {name}"))
        .1
        .split_once("        run: |\n")
        .unwrap()
        .1
        .lines()
        .map_while(|line| {
            line.strip_prefix("          ")
                .or_else(|| line.is_empty().then_some(""))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn run(dir: &Path, script: &str, success: bool) -> String {
    let output = Command::new("bash")
        .args(["-eo", "pipefail", "-c", script])
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("RUNNER_TEMP", dir)
        .env("GITHUB_STEP_SUMMARY", dir.join("summary"))
        .env("GITHUB_REF", "refs/tags/mobile-v1.2.3")
        .env("GITHUB_REF_NAME", "mobile-v1.2.3")
        .env("GITHUB_REF_PROTECTED", "true")
        .env("GITHUB_RUN_ATTEMPT", "1")
        .env("GITHUB_RUN_NUMBER", "42")
        .env("GITHUB_SHA", "abc")
        .env("GITHUB_REPOSITORY", "example/orbist")
        .env("PLATFORM", "all")
        .env("TRACK", "internal")
        .env("DRY_RUN", "false")
        .env("VERSION", "mobile-v1.2.3")
        .output()
        .unwrap();
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), success, "{log}");
    log
}

#[test]
fn e13_store_codes_and_fallbacks() {
    let status = Command::new("node").current_dir(ROOT)
        .args(["--input-type=module", "-e", r#"
import assert from 'node:assert/strict';
import { renderStores } from './site/src/stores.mjs';
const ios = 'https://apps.apple.com/us/app/orbist/id1234567890';
const android = 'https://play.google.com/store/apps/details?id=dev.orbist.android';
const codes = [];
const render = listings => renderStores(listings, async url => { codes.push(url); return '<svg/>'; });
const pending = await render({});
assert.equal(pending.match(/store download pending/g).length, 2);
assert.deepEqual(codes, []);
const html = await render({ios, android});
assert.deepEqual(codes, [ios, android]);
assert.equal(html.match(/<svg/g).length, 2);
assert.ok(html.includes('href="' + ios + '">Get Orbist for iPhone and iPad'));
assert.ok(html.includes('href="' + android + '">Get Orbist for Android'));
for (const bad of [{ios:android}, {android:ios}, {ios:ios.replace('orbist','other')},
                   {ios:ios+'?code=secret'}, {android:android+'&key=pin'}, {ios:'orbist://join?code=x'},
                   {ios:ios.replace('https','http')}, {android:android+'.other'}])
    await assert.rejects(render(bad), /listing/);
assert.deepEqual(codes, [ios, android]);
"#]).status().unwrap();
    assert!(status.success());
}

#[test]
fn e14_preflight_blocks_selected_releases() {
    let tmp = tempfile::tempdir().unwrap();
    let check = step("Report project and credential readiness");
    let preflight = |settings: &str, success| {
        run(
            tmp.path(),
            &format!("cd '{ROOT}'\nGITHUB_REF=refs/heads/main\n{settings}\n{check}"),
            success,
        )
    };
    let log = preflight("DRY_RUN=true PLATFORM=ios", true);
    assert!(log.contains("IOS_CERTIFICATE_PASSWORD") && !log.contains("ANDROID_KEY_ALIAS"));
    let keys = "IOS_CERTIFICATE_BASE64 IOS_CERTIFICATE_PASSWORD IOS_PROFILE_BASE64 IOS_TEAM_ID IOS_WIDGET_PROFILE_BASE64 IOS_NOTIFICATIONS_PROFILE_BASE64 APP_STORE_CONNECT_API_KEY_BASE64 ANDROID_KEYSTORE_BASE64 ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD GOOGLE_PLAY_JSON_BASE64";
    let ready = format!("for key in {keys}; do export \"$key=true\"; done");
    for key in keys.split_whitespace() {
        let log = preflight(&format!("{ready}\nunset {key}"), false);
        assert!(log.contains(key));
    }
    preflight(&ready, true);
    preflight(&format!("{ready}\nTRACK=production"), false);
    preflight(&format!("{ready}\nTRACK=beta"), false);
    preflight(&format!("{ready}\nGITHUB_REF=refs/heads/feature"), false);
    let notes = step("Generate store notes");
    run(tmp.path(), &notes, false);
    run(tmp.path(), &format!("DRY_RUN=true\n{notes}"), true);
    assert!(!tmp.path().join("store-notes.txt").exists());
    assert_eq!(CI.matches("environment: mobile-release").count(), 2);
    for key in keys.split_whitespace() {
        assert_eq!(CI.matches(&format!("secrets.{key} ")).count(), 2);
    }
    preflight(&format!("{ready}\nGITHUB_REF_PROTECTED=false"), false);
    assert_eq!(CI.matches("needs: preflight").count(), 2);
    assert_eq!(
        CI.matches("if: ${{ !inputs.dry_run && inputs.platform")
            .count(),
        2
    );
}

fn pinned() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for path in [
        "scripts",
        "packaging",
        "release-notes/changes",
        "release-notes/releases",
    ] {
        fs::create_dir_all(dir.join(path)).unwrap();
    }
    fs::copy(
        Path::new(ROOT).join("packaging/release-identity.json"),
        dir.join("packaging/release-identity.json"),
    )
    .unwrap();
    fs::copy(
        Path::new(ROOT).join("scripts/release-notes.py"),
        dir.join("scripts/release-notes.py"),
    )
    .unwrap();
    fs::write(dir.join("release-notes/changes/example.json"), format!(r#"{{"entries":[{{"id":"a","kind":"fix","area":"mobile","title":"Reviewed","body":"{}","docsPages":[]}}],"exclusions":[]}}"#, "x".repeat(550))).unwrap();
    fs::write(
        dir.join("release-notes/releases/v1.2.3.json"),
        r#"{"version":"v1.2.3","entries":["a"]}"#,
    )
    .unwrap();
    run(dir, &step("Generate store notes"), true);
    let text = fs::read_to_string(dir.join("store-notes.txt")).unwrap();
    assert_eq!(text, format!("- Reviewed: {}…", "x".repeat(487)));
    tmp
}

#[test]
fn e15_apple_promotion() {
    let tmp = pinned();
    let dir = tmp.path();
    let sign = step("Sign and export IPA");
    fs::create_dir(dir.join("ios")).unwrap();
    fs::copy(
        Path::new(ROOT).join("ios/ExportOptions.plist"),
        dir.join("ios/ExportOptions.plist"),
    )
    .unwrap();
    let signing = |password: &str, team: &str, success| {
        let log = run(
            dir,
            &format!(
                r#"export HOME="$PWD" PATH="$PWD:$PATH" IOS_TEAM_ID={team}
export IOS_PROFILE_BASE64=YXBw IOS_WIDGET_PROFILE_BASE64=d2lkZ2V0 IOS_NOTIFICATIONS_PROFILE_BASE64=bm90aWZpY2F0aW9ucw==
cat > security <<'SH'
#!/bin/sh
case "$1" in
  import) test "$6" = rotated && test "$(cat "$2")" = fake ;;
  cms) python3 -c '
import plistlib, sys
target = sys.stdin.read()
app = "TEAM.dev.orbist.ios" + ("" if target == "app" else "." + target)
plistlib.dump(dict(TeamIdentifier=["TEAM"], UUID=target, Entitlements={{"application-identifier":app}}), sys.stdout.buffer)' ;;
esac
SH
chmod +x security
CERT=ZmFrZQ== PASSWORD={password}
openssl() {{ echo keychain; }}
base64() {{ command base64 -d; }}
bundle() {{ test -z "$CERT$PASSWORD$IOS_PROFILE_BASE64$IOS_WIDGET_PROFILE_BASE64$IOS_NOTIFICATIONS_PROFILE_BASE64"; echo "$@"; }}
{sign}"#
            ),
            success,
        );
        assert!(
            !dir.join("dist.p12").exists() && !log.contains(password) && !log.contains("ZmFrZQ==")
        );
        log
    };
    assert!(!signing("revoked", "TEAM", false).contains("fastlane gym"));
    assert!(signing("rotated", "OTHER", false).contains("Wrong team"));
    let args = signing("rotated", "TEAM", true);
    let plist = fs::read_to_string(dir.join("ExportOptions.plist")).unwrap();
    for id in [
        "dev.orbist.ios",
        "dev.orbist.ios.widget",
        "dev.orbist.ios.notifications",
    ] {
        assert!(plist.contains(&format!("<key>{id}</key>")));
    }
    for arg in [
        "fastlane gym",
        "--scheme Infinitary",
        "Apple Distribution",
        "MARKETING_VERSION=1.2.3",
        "CURRENT_PROJECT_VERSION=42",
        "Orbist.ipa",
    ] {
        assert!(args.contains(arg), "{args}");
    }
    for track in ["internal", "testflight", "beta", "production"] {
        let log = run(
            dir,
            &format!(
                r#"TRACK={track}
API_KEY=ZmFrZQ==
base64() {{ command base64 -d; }}
bundle() {{ test -z "$API_KEY"; test "$(cat "$RUNNER_TEMP/api.json")" = fake; echo "$@"; echo "$PILOT_CHANGELOG"; }}
{}"#,
                step("Upload to App Store Connect (${{ env.TRACK }})")
            ),
            true,
        );
        assert!(!dir.join("api.json").exists() && !log.contains("ZmFrZQ=="));
        assert!(log.contains("--app_identifier dev.orbist.ios --ipa Orbist.ipa"));
        let notes = fs::read_to_string(dir.join("store-notes.txt")).unwrap();
        if track == "production" {
            assert!(log.contains("deliver") && log.contains("--submit_for_review"));
            assert_eq!(
                fs::read_to_string(
                    dir.join("packaging/app-store/metadata/en-US/release_notes.txt")
                )
                .unwrap(),
                notes
            );
        } else {
            assert!(log.contains("pilot upload") && log.contains(&notes));
        }
    }
}

#[test]
fn e16_play_promotion() {
    let tmp = pinned();
    let dir = tmp.path();
    let sign = step("Sign release bundle");
    for (key, expected) in [("ZmFrZQ==", "fake"), ("bmV3", "new")] {
        let log = run(
            dir,
            &format!(
                r#"KEYSTORE={key}
function ./gradlew {{ test "$(cat "$ANDROID_KEYSTORE_PATH")" = {expected}; test -z "$KEYSTORE"; echo "$@"; }}
{sign}"#
            ),
            true,
        );
        assert!(
            log.contains(":app:bundleRelease -Porbist.versionCode=42 -Porbist.versionName=1.2.3")
        );
        assert!(!dir.join("upload.jks").exists() && !log.contains(key));
    }
    for (input, track) in [
        ("internal", "internal"),
        ("testflight", "internal"),
        ("beta", "beta"),
        ("production", "production"),
    ] {
        let log = run(
            dir,
            &format!(
                r#"TRACK={input}
SERVICE_ACCOUNT=ZmFrZQ==
bundle() {{ test -z "$SERVICE_ACCOUNT"; test "$(cat "$RUNNER_TEMP/play.json")" = fake; echo "$@"; }}
{}"#,
                step("Upload to Google Play (${{ env.TRACK }})")
            ),
            true,
        );
        assert!(!dir.join("play.json").exists() && !log.contains("ZmFrZQ=="));
        assert!(
            log.contains("fastlane supply") && log.contains("--package_name dev.orbist.android")
        );
        assert!(log.contains(&format!("--track {track} --release_status completed")));
        assert!(log.contains("--aab android/app/build/outputs/bundle/release/app-release.aab"));
        assert_eq!(
            fs::read(dir.join("packaging/play-store/metadata/en-US/changelogs/default.txt"))
                .unwrap(),
            fs::read(dir.join("store-notes.txt")).unwrap()
        );
    }
    fs::write(
        dir.join("packaging/play-store/metadata/en-US/changelogs/42.txt"),
        "stale",
    )
    .unwrap();
    let upload = step("Upload to Google Play (${{ env.TRACK }})");
    let log = run(
        dir,
        &format!("SERVICE_ACCOUNT=ZmFrZQ==\nbundle() {{ echo uploaded; }}\n{upload}"),
        false,
    );
    assert!(log.contains("override") && !log.contains("uploaded"));
    run(dir, &format!("KEYSTORE='revoked!'\n{sign}"), false);
    assert!(!dir.join("upload.jks").exists());
}

#[test]
fn e17_rollout_gates() {
    assert!(CI.contains("group: mobile-release\n  cancel-in-progress: false"));
    assert_eq!(
        CI.matches("github.run_attempt == 1 && github.ref_protected")
            .count(),
        2
    );
    let gate = step("Check rollout");
    let tmp = tempfile::tempdir().unwrap();
    let invoke = |settings: &str, success| {
        run(
            tmp.path(),
            &format!(
                r#"
TRACK=production TESTER_SIGNOFF=true EVIDENCE_RUN=101
PRIOR=beta SHA=abc NUMBER=41
{settings}
gh() {{
  case "$*" in
    *101/jobs*) echo '{{"jobs":[{{"name":"ios","conclusion":"success","steps":[{{"name":"Upload to App Store Connect ('"$PRIOR"')","conclusion":"success"}}]}},{{"name":"android","conclusion":"success","steps":[{{"name":"Upload to Google Play ('"$PRIOR"')","conclusion":"success"}}]}}]}}' ;;
    *runs/101*) echo '{{"path":".github/workflows/mobile-release.yml","head_sha":"'"$SHA"'","head_branch":"mobile-v1.2.3","run_number":'"$NUMBER"',"conclusion":"success"}}' ;;
    *) exit 1 ;;
  esac
}}
{gate}"#
            ),
            success,
        )
    };
    invoke("", true);
    invoke("TRACK=beta PRIOR=internal", true);
    for invalid in [
        "GITHUB_RUN_ATTEMPT=2",
        "MOBILE_ROLLOUT_PAUSED=true",
        "NUMBER=42",
        "SHA=other",
        "GITHUB_REF_NAME=mobile-v1.2.4",
        "TESTER_SIGNOFF=false",
        "EVIDENCE_RUN=",
        "PRIOR=internal",
    ] {
        invoke(invalid, false);
    }
}
