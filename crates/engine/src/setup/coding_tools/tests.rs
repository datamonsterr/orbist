use super::run;
use std::collections::BTreeMap;

#[test]
fn pin_preview_reuse_and_verified_upgrade() {
    let desired = BTreeMap::from([("codex".into(), "2.0.0".into())]);
    let mut calls = vec![];
    let mut installed = "1.0.0";
    let mut runner = |tool: &str, version: Option<&str>| {
        assert_eq!(tool, "codex");
        calls.push(version.map(str::to_owned));
        if version.is_some() {
            installed = "2.0.0";
        }
        Ok(Some(format!("codex-cli {installed}")))
    };
    assert_eq!(
        run(&desired, false, &mut runner).unwrap()["codex"]["status"],
        "update"
    );
    assert_eq!(
        run(&desired, true, &mut runner).unwrap()["codex"]["status"],
        "installed"
    );
    assert_eq!(
        run(&desired, true, &mut runner).unwrap()["codex"]["status"],
        "reused"
    );
    assert_eq!(calls, [None, None, Some("2.0.0".into()), None, None]);
}

#[test]
fn reject_unverified_install_and_untrusted_package_input() {
    let desired = BTreeMap::from([("claude".into(), "2.0.0".into())]);
    assert!(run(&desired, true, |_, _| Ok(Some("1.0.0".into()))).is_err());
    for (name, version) in [
        ("codex", "1.2.3;echo"),
        ("unknown", "1.2.3"),
        ("agy", "https://test"),
    ] {
        let desired = BTreeMap::from([(name.into(), version.into())]);
        assert!(run(&desired, true, |_, _| unreachable!()).is_err());
    }
}

#[test]
fn vendor_artifact_must_match_approved_release() {
    use sha2::{Digest, Sha512};
    use std::fmt::Write as _;
    let mut sha512 = String::new();
    for byte in Sha512::digest(b"valid") {
        write!(sha512, "{byte:02x}").unwrap();
    }
    let mut release = super::agy::Release {
        version: "1.5.32".into(),
        url: "https://storage.googleapis.com/antigravity-public/antigravity-cli/agy.exe".into(),
        sha512,
    };
    assert!(release.verify("1.5.32", b"valid").is_ok());
    assert!(release.verify("1.5.31", b"valid").is_err());
    assert!(release.verify("1.5.32", b"other").is_err());
    for path in [
        "../agy.exe",
        "a/%2E%2e/agy",
        "a/.%2E/agy",
        "..%2fagy",
        "a/%252e%252e/agy",
        r"..\agy",
    ] {
        release.url =
            format!("https://storage.googleapis.com/antigravity-public/antigravity-cli/{path}");
        assert!(release.verify("latest", b"valid").is_err(), "{path}");
    }
    release.url = "https://unapproved.example/agy.exe".into();
    assert!(release.verify("latest", b"valid").is_err());
    for url in [
        "https://storage.googleapis.com/antigravity-public/antigravity-cli/../other/agy.exe",
        "https://storage.googleapis.com/antigravity-public/antigravity-cli/..\\agy.exe",
    ] {
        release.url = url.into();
        assert!(release.verify("latest", b"valid").is_err(), "{url}");
    }
}
