#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/release.rs"]
mod release;

use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use orbist_engine::execution::{
    FeedError, InstallStep, Installation, Phase, ReleaseChannel, ReleaseHost, UpdateHost,
    offer_release, register_install, update_now, update_state,
};
use orbist_store::Store;
use release::{Published, publish, script};

fn run(release: &Published, directory: &Path) -> (Phase, Vec<String>, String) {
    let program = directory.join("orbist");
    fs::write(&program, script("0.1.0", 0)).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let mut journal = Store::open(&directory.join("updates.redb")).unwrap();
    let mut host = ReleaseHost::new(&program, &release.key).unwrap();
    register_install(
        &mut journal,
        "box",
        Installation {
            version: "0.1.0".to_owned(),
            ..Installation::default()
        },
    )
    .unwrap();
    let manifest = host.latest(&release.url).unwrap();
    offer_release(&mut journal, "box", &manifest).unwrap();
    update_now(&mut journal, "box", &mut host).unwrap();
    let state = update_state(&journal, "box").unwrap();
    let installed = fs::read_to_string(&program).unwrap();
    (state.phase, state.status, installed)
}

fn scratch() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn a_signed_release_is_swapped_in_and_health_checked() {
    let new = script("0.2.0", 0);
    let release = publish(&new, false, false).expect("publish test feed");

    let (phase, _, installed) = run(&release, scratch().path());

    assert_eq!(phase, Phase::Admitting);
    assert_eq!(installed, new);
}

#[test]
fn forged_metadata_or_artifacts_never_replace_the_program() {
    for (metadata, artifact, reason) in [
        (true, false, "unsigned metadata"),
        (false, true, "invalid platform signature"),
    ] {
        let release = publish(&script("0.2.0", 0), metadata, artifact).expect("publish test feed");

        let (phase, status, installed) = run(&release, scratch().path());

        assert_eq!(phase, Phase::Idle, "{reason}");
        assert_eq!(status, [reason]);
        assert_eq!(installed, script("0.1.0", 0));
    }
}

#[test]
fn a_release_that_fails_its_health_check_is_rolled_back() {
    let release = publish(&script("0.2.0", 1), false, false).expect("publish test feed");

    let (_, _, installed) = run(&release, scratch().path());

    assert_eq!(installed, script("0.1.0", 0));
}

#[test]
fn the_swap_check_reads_the_free_space_of_the_install_volume() {
    let release = publish(&script("0.2.0", 0), false, false).expect("publish test feed");
    let directory = scratch();
    let host = ReleaseHost::new(&directory.path().join("orbist"), &release.key).unwrap();

    let free = UpdateHost::free_bytes(&host);

    assert!(free > 0 && free < u64::MAX);
}

#[test]
fn keyed_polling_verifies_before_notification_and_keeps_the_install_signature() {
    let release = publish(&script("0.2.0", 0), false, false).expect("publish test feed");
    let directory = scratch();
    let program = directory.path().join("orbist");
    let mut host = ReleaseHost::for_updates(&program, Some(&release.key)).unwrap();
    let raw = host
        .channel_latest(ReleaseChannel::Nightly, Some(&release.url))
        .unwrap();
    assert!(host.metadata_signed(&raw));

    let forged = publish(&script("0.2.0", 0), true, false).expect("publish test feed");
    let mut host = ReleaseHost::for_updates(&program, Some(&forged.key)).unwrap();
    assert!(
        host.channel_latest(ReleaseChannel::Stable, Some(&forged.url))
            .is_none()
    );
    let mut notify = ReleaseHost::for_updates(&program, None).unwrap();
    let raw = notify
        .channel_latest(ReleaseChannel::Stable, Some(&forged.url))
        .unwrap();
    assert!(!notify.metadata_signed(&raw));
    assert!(ReleaseHost::packaged(Path::new("/usr/bin/orbist")));
}

#[test]
fn health_probe_accepts_a_tag_for_an_unprefixed_binary_version() {
    let directory = scratch();
    let program = directory.path().join("orbist");
    fs::write(&program, script("0.2.0", 0)).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let release = publish(&script("0.2.0", 0), false, false).expect("publish test feed");
    let mut host = ReleaseHost::new(&program, &release.key).unwrap();
    host.apply("v0.2.0", InstallStep::Health).unwrap();
    assert!(host.apply("v0.2.1", InstallStep::Health).is_err());
}

fn serve_feed(routes: Vec<(&'static str, &'static str, Vec<u8>)>) -> String {
    use std::{
        collections::BTreeMap,
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };
    let map: BTreeMap<String, (&'static str, Vec<u8>)> = routes
        .into_iter()
        .map(|(path, status, body)| (path.to_owned(), (status, body)))
        .collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut header = String::new();
            while reader.read_line(&mut header).unwrap() > 2 {
                header.clear();
            }
            let path = request.split_whitespace().nth(1).unwrap_or_default();
            let (status, body) = map
                .get(path)
                .cloned()
                .unwrap_or(("404 Not Found", Vec::new()));
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    base
}

#[test]
fn fetch_channel_reports_specific_errors_and_accepts_signed_v0_1_1_manifest() {
    let directory = scratch();
    let program = directory.path().join("orbist");
    let mut host = ReleaseHost::for_updates(&program, None).unwrap();

    let empty = serve_feed(vec![]);
    let err = host
        .fetch_channel(
            ReleaseChannel::Stable,
            Some(&format!("{empty}/update-manifest.json")),
        )
        .unwrap_err();
    assert!(matches!(err, FeedError::NotFound { channel: "stable" }));
    assert!(err.to_string().contains("404"));

    let server_err = serve_feed(vec![(
        "/update-manifest.json",
        "500 Internal Server Error",
        Vec::new(),
    )]);
    let err = host
        .fetch_channel(
            ReleaseChannel::Stable,
            Some(&format!("{server_err}/update-manifest.json")),
        )
        .unwrap_err();
    assert!(matches!(err, FeedError::Status(500)));

    let bad_json = serve_feed(vec![("/update-manifest.json", "200 OK", b"{".to_vec())]);
    let err = host
        .fetch_channel(
            ReleaseChannel::Stable,
            Some(&format!("{bad_json}/update-manifest.json")),
        )
        .unwrap_err();
    assert!(matches!(err, FeedError::Manifest(_)));

    let manifest = serde_json::json!({
        "schemaVersion": 1,
        "version": "v0.1.1",
        "channel": "stable",
        "minSupportedVersion": "v0.0.0",
        "releaseNotesUrl": "https://orbister.github.io/orbist/docs/whats-new/",
        "artifacts": [],
        "changes": []
    })
    .to_string()
    .into_bytes();
    let unsigned = serve_feed(vec![("/update-manifest.json", "200 OK", manifest.clone())]);
    let release = publish(&script("0.1.1", 0), false, false).expect("publish test feed");
    let mut keyed = ReleaseHost::for_updates(&program, Some(&release.key)).unwrap();
    let err = keyed
        .fetch_channel(
            ReleaseChannel::Stable,
            Some(&format!("{unsigned}/update-manifest.json")),
        )
        .unwrap_err();
    assert!(matches!(err, FeedError::MissingSignature(_)));

    let forged = serve_feed(vec![
        ("/update-manifest.json", "200 OK", manifest),
        (
            "/update-manifest.json.minisig",
            "200 OK",
            b"invalid".to_vec(),
        ),
    ]);
    let err = keyed
        .fetch_channel(
            ReleaseChannel::Stable,
            Some(&format!("{forged}/update-manifest.json")),
        )
        .unwrap_err();
    assert!(matches!(err, FeedError::InvalidSignature));

    let alg = minisign::KeyAlgorithm::Ed25519;
    let signer = minisign::KeyPair::generate_unencrypted_keypair(alg).unwrap();
    let v011 = serde_json::json!({
        "schemaVersion": 1,
        "version": "v0.1.1",
        "channel": "stable",
        "minSupportedVersion": "v0.0.0",
        "releaseNotesUrl": "https://orbister.github.io/orbist/docs/whats-new/",
        "artifacts": [],
        "changes": []
    })
    .to_string()
    .into_bytes();
    let cursor = std::io::Cursor::new(&v011);
    let sig = minisign::sign(None, &signer.sk, cursor, None, None)
        .unwrap()
        .into_string()
        .into_bytes();
    let signed_feed = serve_feed(vec![
        ("/update-manifest.json", "200 OK", v011.clone()),
        ("/update-manifest.json.minisig", "200 OK", sig),
    ]);
    let mut trusted = ReleaseHost::for_updates(&program, Some(&signer.pk.to_base64())).unwrap();
    let fetched = trusted
        .fetch_channel(
            ReleaseChannel::Stable,
            Some(&format!("{signed_feed}/update-manifest.json")),
        )
        .unwrap();
    assert_eq!(fetched.as_bytes(), v011);
}

#[test]
fn a_previous_slot_that_is_not_a_file_is_never_restored_over_the_program() {
    orbist_trace::skip!("Checks backup validation in a disposable directory");
    let release = publish(&script("0.2.0", 1), false, false).expect("publish test feed");
    let directory = scratch();
    let slot = directory.path().join("orbist.previous");
    fs::create_dir(&slot).expect("create occupied slot");
    let program = directory.path().join("orbist");
    fs::write(&program, script("0.1.0", 0)).expect("write original program");
    let mut host = ReleaseHost::new(&program, &release.key).expect("create release host");

    assert!(!UpdateHost::restore(&mut host, "0.1.0"));
    assert!(program.is_file() && slot.is_dir());
}
