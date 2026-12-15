use orbist_cloud::*;
use orbist_engine::{execution::Scrubber, personal_cloud::*};
use serde_json::json;
type Test = Result<(), Box<dyn std::error::Error>>;

#[test]
fn isolate_after_sync() -> Test {
    let kit = PrivateKey::generate();
    let other = PrivateKey::generate();
    let mut keys = Custody::new(Id::default(), kit.public());
    let pin = keys.pin();
    let old = keys.seal(1, 0, b"yesterday")?;
    assert!(keys.isolate(&other, &kit).is_err());
    assert!(keys.isolate(&kit, &other)?.historical_exposure);
    let fresh = keys.seal(2, 1, b"today")?;
    assert_eq!(&*pin.open(&kit, 1, &old)?, b"yesterday");
    assert!(pin.open(&kit, 2, &fresh).is_err());
    assert_eq!(&*pin.open(&other, 2, &fresh)?, b"today");
    Ok(())
}

#[test]
fn confirm_restore() -> Test {
    let dir = tempfile::tempdir()?;
    let target = dir.path().join("workspace");
    std::fs::write(&target, b"dirty")?;
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let bytes = keys.seal(1, 0, b"verified")?;
    let copy = Confirmed::verified(keys.pin(), &kit, 1, 20, &bytes)?;
    let mut host = Recovery::new(target.clone(), keys.pin());
    assert!(
        host.preview_restore(&copy, &PrivateKey::generate(), 30)
            .is_err()
    );
    let preview = host.preview_restore(&copy, &kit, 30)?;
    assert_eq!(
        (preview.workspace, preview.revision, preview.confirmed_at),
        (Id::default(), 1, 20)
    );
    assert_eq!(preview.destination, target);
    assert_eq!(preview.local_bytes_at_risk, 5);
    host.cancel();
    assert!(host.confirm_restore(preview.id, &kit, 31).is_err());
    assert_eq!(std::fs::read(&target)?, b"dirty");
    let preview = host.preview_restore(&copy, &kit, 31)?;
    std::fs::write(&target, b"other")?;
    assert!(host.confirm_restore(preview.id, &kit, 32).is_err());
    assert_eq!(std::fs::read(&target)?, b"other");
    let preview = host.preview_restore(&copy, &kit, 32)?;
    assert!(host.confirm_restore(preview.id, &kit, 5000).is_err());
    let preview = host.preview_restore(&copy, &kit, 5001)?;
    assert_eq!(host.confirm_restore(preview.id, &kit, 5002)?, 1);
    assert!(host.confirm_restore(preview.id, &kit, 5003).is_err());
    assert_eq!(std::fs::read(&target)?, b"verified");
    assert_eq!(std::fs::read(host.rollback_path())?, b"other");
    Ok(())
}

#[test]
fn encrypted_categories() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let peer = PrivateKey::generate();
    let mut keys = Custody::new(Id::default(), kit.public());
    keys.authorize(peer.public())?;
    let mut sync = Sync::new(Destination::default(), Id::default());
    let source: Vec<_> = DEFAULT_CATEGORIES
        .iter()
        .map(|&category| {
            (
                category,
                if category == Category::Checkpoints {
                    json!({"objective":"planted-value"})
                } else {
                    json!({"name":"planted-value"})
                },
            )
        })
        .collect();
    let store = Store::create(
        &dir.path().join("provider"),
        Destination::default(),
        Id::default(),
    )?;
    let scrub = Scrubber::new([])?;
    let op = Id::new(3)?;
    sync.stage(&keys, op, &source, &scrub)?;
    let service = Service::default();
    sync.retry(&keys, &service, &store, 10)?;
    let bytes = store.read(op)?;
    assert!(!bytes.windows(13).any(|v| v == b"planted-value"));
    let pin = keys.pin();
    let data = pin.open(&peer, 1, &bytes)?;
    let received: Vec<(Category, serde_json::Value)> = serde_json::from_slice(&data)?;
    assert_eq!(received, source);
    assert!(pin.open(&PrivateKey::generate(), 1, &bytes).is_err());
    assert!(pin.open(&peer, 2, &bytes).is_err());
    let foreign = Custody::new(Id::new(2)?, kit.public());
    assert!(foreign.pin().open(&kit, 1, &bytes).is_err());
    let lease = keys.lease(peer.public(), 1)?;
    keys.revoke(peer.public())?;
    assert!(keys.validate(&lease, 1).is_err());
    let new = keys.seal(2, 1, b"next")?;
    assert!(pin.open(&peer, 2, &new).is_err());
    Ok(())
}

#[test]
fn exclusions() -> Test {
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let mut sync = Sync::new(Destination::default(), Id::default());
    let scrub = Scrubber::new(["forbidden-secret".into()])?;
    sync.policy.excluded.insert(Category::Tools);
    let source = [
        (Category::Tools, json!({"name":"forbidden-tool"})),
        (Category::RawEdits, json!("forbidden-edit")),
        (
            Category::Checkpoints,
            json!({"objective":"safe forbidden-secret","patch":"forbidden","artifact":"forbidden-delta"}),
        ),
        (
            Category::Preferences,
            json!({"cookies":"forbidden","capacity":"forbidden","cache":"forbidden","token":"forbidden","name":"safe"}),
        ),
    ];
    sync.stage(&keys, Id::default(), &source, &scrub)?;
    let payload = keys
        .pin()
        .open(&kit, 1, sync.pending_bytes().ok_or(Reason::Invalid)?)?;
    let text = std::str::from_utf8(&payload)?;
    assert!(text.contains("safe"));
    assert!(!text.contains("forbidden"));
    assert!(!format!("{sync:?}").contains("forbidden"));
    Ok(())
}

#[test]
fn secret_consent() -> Test {
    let first = PrivateKey::generate();
    let second = PrivateKey::generate();
    let mut policy = SyncPolicy::default();
    let dest = Destination::default();
    let workspace = Id::new(9)?;
    let consent = SecretConsent {
        workspace,
        destination: dest,
        recipient: first.public(),
        reference: Id::default(),
    };
    let value = "planted-secret".into();
    assert!(policy.wrap_secret(consent, &value).is_err());
    policy.secret = Some(consent);
    let staged = policy.wrap_secret(consent, &value)?;
    assert!(policy.edits.is_none());
    assert!(
        policy
            .send_secret(
                &staged,
                Destination {
                    instance: Id::new(2)?,
                    ..dest
                }
            )
            .is_err()
    );
    let bytes = policy.send_secret(&staged, dest)?;
    assert!(second.unwrap_secret(bytes).is_err());
    assert_eq!(&*first.unwrap_secret(bytes)?, b"planted-secret");
    policy.secret = None;
    assert!(policy.send_secret(&staged, dest).is_err());
    Ok(())
}

#[test]
fn stalled_copy_keeps_previous_receipt() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let mut sync = Sync::new(Destination::default(), Id::default());
    let store = Store::create(
        &dir.path().join("copies"),
        Destination::default(),
        Id::default(),
    )?;
    let mut service = Service::default();
    let source = [(Category::Preferences, json!({"name":"value"}))];
    let scrub = Scrubber::new([])?;
    let mut offline = Sync::new(Destination::default(), Id::default());
    offline.stage(&keys, Id::new(4)?, &source, &scrub)?;
    sync.stage(&keys, Id::new(1)?, &source, &scrub)?;
    sync.retry(&keys, &service, &store, 20)?;
    assert_eq!(
        offline.retry(&keys, &service, &store, 21),
        Err(Reason::Stale)
    );
    assert!(store.read(Id::new(4)?).is_err());
    sync.stage(&keys, Id::new(2)?, &source, &scrub)?;
    service.limits = Service::new(Destination {
        kind: ProviderKind::OrbistManaged,
        ..Destination::default()
    })
    .limits;
    for limit in &mut service.limits {
        limit.limit = 0;
    }
    assert_eq!(
        sync.retry(&keys, &service, &store, 30),
        Err(Reason::Full(Resource::Storage))
    );
    assert_eq!(sync.last(), Some((1, 20)));
    assert_eq!(sync.stalled, Some(Reason::Full(Resource::Storage)));
    let state = dir.path().join("sync");
    sync.save(&keys, &state)?;
    let vault = keys.vault_record()?;
    let pin = keys.pin();
    drop(sync);
    drop(keys);
    let mut keys = Custody::from_vault(pin, &vault)?;
    let mut sync = Sync::resume(&keys, &state, Destination::default(), SyncPolicy::default())?;
    assert_eq!(sync.last(), Some((1, 20)));
    assert_eq!(sync.stalled, Some(Reason::Full(Resource::Storage)));
    assert_eq!(sync.status().pending, 1);
    assert_eq!(sync.status().categories, [Category::Preferences]);
    std::fs::write(&state, b"tampered")?;
    assert!(Sync::resume(&keys, &state, Destination::default(), SyncPolicy::default()).is_err());
    service.limits.clear();
    sync.retry(&keys, &service, &store, 40)?;
    assert_eq!(sync.last(), Some((2, 40)));
    assert!(sync.pending_bytes().is_none());
    let peer = PrivateKey::generate();
    keys.authorize(peer.public())?;
    sync.stage(&keys, Id::new(3)?, &source, &scrub)?;
    keys.revoke(peer.public())?;
    assert_eq!(sync.retry(&keys, &service, &store, 50), Err(Reason::Stale));
    assert!(store.read(Id::new(3)?).is_err());
    Ok(())
}
