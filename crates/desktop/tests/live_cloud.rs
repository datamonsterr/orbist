#![allow(clippy::expect_used)]
#![cfg(unix)]

mod common;

use common::served::Served;
use orbist_desktop::sources::DeviceSource;
use orbist_engine::execution::Programs;
use orbist_protocol::cloud::{Change, SignInChoice};
use orbist_protocol::{LocalReply, LocalRequest};

#[test]
fn skip_is_durable_and_stale_choices_leave_the_live_view_unchanged() {
    let folder = tempfile::tempdir().expect("desktop profile");
    let home = Served::new(folder.path(), Programs::none());
    let initial = home.cloud().expect("local service supports cloud status");
    assert!(!initial.identity.skipped);
    let skip = LocalRequest::SignIn(Change::new(&initial, SignInChoice::Skip));
    assert!(matches!(
        home.cloud_request(skip),
        Ok(LocalReply::Identity(identity)) if identity.skipped
    ));
    let current = home.cloud().expect("updated service view");
    assert!(current.identity.skipped);
    assert_eq!(current.routes, initial.routes);
    assert!(current.identity.issuer.is_none());
    let stale = LocalRequest::SignIn(Change::new(&initial, SignInChoice::Google));
    assert!(home.cloud_request(stale).is_err());
    assert_eq!(home.cloud(), Some(current.clone()));
    drop(home);
    let reopened = Served::new(folder.path(), Programs::none());
    assert_eq!(
        reopened.cloud().expect("saved identity").identity,
        current.identity
    );
}

#[test]
fn live_recovery_uses_only_handles_and_requires_current_local_contents() -> anyhow::Result<()> {
    use orbist_cloud::{Category, Custody, Destination, Id, PrivateKey, Service, Store};
    use orbist_desktop::live::Home;
    use orbist_engine::{
        execution::Scrubber,
        personal_cloud::{Confirmed, Sync},
    };
    use orbist_headless::{CloudRuntime, UnlockedRecovery, testing::Embedded};
    use orbist_protocol::cloud::RestoreRequest;

    let folder = tempfile::tempdir()?;
    let path = folder.path();
    let target = path.join("workspace");
    std::fs::write(&target, b"dirty")?;
    let id = Id::default();
    let local = Destination::default();
    let store = Store::create(&path.join("store"), local, id)?;
    let provider = Service::default();
    let kit = PrivateKey::generate();
    let keys = Custody::new(id, kit.public());
    let mut sync = Sync::new(local, id);
    sync.stage(
        &keys,
        id,
        &[(Category::Preferences, serde_json::json!({"name":"theme"}))],
        &Scrubber::new([])?,
    )?;
    let sealed = sync.pending_bytes().expect("staged copy");
    let copy = Confirmed::verified(keys.pin(), &kit, 1, 20, sealed)?;
    sync.retry(&keys, &provider, &store, 20)?;
    let recovery = UnlockedRecovery::new(keys.pin(), kit, copy, id, target.clone())?;
    let runtime = CloudRuntime {
        recovery: Some(recovery),
        providers: vec![(provider, store)],
        sync: Some((sync, keys, path.join("sync"))),
        ..CloudRuntime::default()
    };
    let _service = Embedded::start_with_cloud(path, Programs::none(), runtime)?;
    let home = Home::connect(path, path)?;
    home.settle();
    let view = home.cloud().expect("cloud status");
    let request = RestoreRequest {
        copy: id,
        proof: home.cloud_details().proof.expect("unlocked proof"),
    };
    let preview = || {
        let result = home.cloud_request(LocalRequest::PreviewRestore(Change::new(
            &view,
            request.clone(),
        )));
        let Ok(LocalReply::RecoveryPreview(copy)) = result else {
            anyhow::bail!("missing preview: {result:?}")
        };
        assert_eq!(copy.confirmed_at, 20);
        Ok(LocalRequest::ConfirmRestore(Change::new(&view, copy.id)))
    };
    let confirm = preview()?;
    assert_eq!(std::fs::read(&target)?, b"dirty");
    std::fs::write(&target, b"edited")?;
    assert!(home.cloud_request(confirm).is_err());
    assert_eq!(std::fs::read(&target)?, b"edited");
    assert_eq!(home.cloud_request(preview()?), Ok(LocalReply::Restored(1)));
    assert_eq!(
        std::fs::read(path.join("workspace.orbist-rollback"))?,
        b"edited"
    );
    assert!(std::fs::read_to_string(&target)?.contains("theme"));
    Ok(())
}
