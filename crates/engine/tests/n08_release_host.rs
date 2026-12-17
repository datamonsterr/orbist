#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "support/release.rs"]
mod release;

use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use orbist_engine::execution::{
    InstallStep, Installation, Phase, ReleaseChannel, ReleaseHost, UpdateHost, offer_release,
    register_install, update_now, update_state,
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
    let release = publish(&new, false, false);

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
        let release = publish(&script("0.2.0", 0), metadata, artifact);

        let (phase, status, installed) = run(&release, scratch().path());

        assert_eq!(phase, Phase::Idle, "{reason}");
        assert_eq!(status, [reason]);
        assert_eq!(installed, script("0.1.0", 0));
    }
}

#[test]
fn a_release_that_fails_its_health_check_is_rolled_back() {
    let release = publish(&script("0.2.0", 1), false, false);

    let (_, _, installed) = run(&release, scratch().path());

    assert_eq!(installed, script("0.1.0", 0));
}

#[test]
fn the_swap_check_reads_the_free_space_of_the_install_volume() {
    let release = publish(&script("0.2.0", 0), false, false);
    let directory = scratch();
    let host = ReleaseHost::new(&directory.path().join("orbist"), &release.key).unwrap();

    let free = UpdateHost::free_bytes(&host);

    assert!(free > 0 && free < u64::MAX);
}

#[test]
fn keyed_polling_verifies_before_notification_and_keeps_the_install_signature() {
    let release = publish(&script("0.2.0", 0), false, false);
    let directory = scratch();
    let program = directory.path().join("orbist");
    let mut host = ReleaseHost::for_updates(&program, Some(&release.key)).unwrap();
    let raw = host
        .channel_latest(ReleaseChannel::Nightly, Some(&release.url))
        .unwrap();
    assert!(host.metadata_signed(&raw));

    let forged = publish(&script("0.2.0", 0), true, false);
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
    let release = publish(&script("0.2.0", 0), false, false);
    let mut host = ReleaseHost::new(&program, &release.key).unwrap();
    host.apply("v0.2.0", InstallStep::Health).unwrap();
    assert!(host.apply("v0.2.1", InstallStep::Health).is_err());
}
