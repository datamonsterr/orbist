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

#[test]
fn restore_refuses_a_replayed_older_signed_snapshot() -> Test {
    let dir = tempfile::tempdir()?;
    let target = dir.path().join("workspace");
    std::fs::write(&target, b"local")?;
    let marks = dir.path().join("marks");
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let pin = keys.pin();
    let first = keys.seal(1, 0, b"first")?;
    let second = keys.seal(2, 1, b"second")?;
    let third = keys.seal(3, 2, b"third")?;
    let older = Confirmed::verified(pin, &kit, 1, 10, &first)?;
    let current = Confirmed::verified(pin, &kit, 2, 20, &second)?;
    let newest = Confirmed::verified(pin, &kit, 3, 30, &third)?;
    let mut writer = HighWater::open(&marks)?;
    writer.record(pin, &second)?;
    let mut host = Recovery::with_marks(target.clone(), pin, HighWater::open(&marks)?);
    assert_eq!(
        host.preview_restore(&older, &kit, 40).map(|_| ()),
        Err(Reason::Stale)
    );
    assert_eq!(std::fs::read(&target)?, b"local");
    let preview = host.preview_restore(&current, &kit, 40)?;
    writer.record(pin, &third)?;
    assert_eq!(
        host.confirm_restore(preview.id, &kit, 41),
        Err(Reason::Stale)
    );
    assert_eq!(std::fs::read(&target)?, b"local");
    let preview = host.preview_restore(&newest, &kit, 42)?;
    assert_eq!(host.confirm_restore(preview.id, &kit, 43)?, 3);
    assert_eq!(std::fs::read(&target)?, b"third");
    assert_eq!(
        host.preview_restore(&current, &kit, 44).map(|_| ()),
        Err(Reason::Stale)
    );
    let mut fresh = Recovery::with_marks(
        dir.path().join("other"),
        pin,
        HighWater::open(&dir.path().join("empty"))?,
    );
    assert!(fresh.preview_restore(&older, &kit, 45).is_ok());
    Ok(())
}

#[test]
fn sync_records_its_own_copies_in_the_high_water_mark() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let pin = keys.pin();
    let store = Store::create(
        &dir.path().join("copies"),
        Destination::default(),
        Id::default(),
    )?;
    let marks = dir.path().join("marks");
    let mut sync = Sync::new(Destination::default(), Id::default());
    sync.guard(HighWater::open(&marks)?);
    let source = [(Category::Preferences, json!({"name":"value"}))];
    let scrub = Scrubber::new([])?;
    sync.stage(&keys, Id::new(1)?, &source, &scrub)?;
    let first = sync.pending_bytes().ok_or(Reason::Invalid)?.to_vec();
    sync.retry(&keys, &Service::default(), &store, 10)?;
    sync.stage(&keys, Id::new(2)?, &source, &scrub)?;
    sync.retry(&keys, &Service::default(), &store, 20)?;
    let observer = HighWater::open(&marks)?;
    assert_eq!(observer.check(pin, &first), Err(Reason::Stale));
    assert_eq!(observer.check(pin, &store.read(Id::new(2)?)?), Ok(()));
    Ok(())
}

#[test]
fn transient_failures_back_off_with_a_bound() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let store = Store::create(
        &dir.path().join("copies"),
        Destination::default(),
        Id::default(),
    )?;
    let mut service = Service::default();
    service.limits = Service::new(Destination {
        kind: ProviderKind::OrbistManaged,
        ..Destination::default()
    })
    .limits;
    for limit in &mut service.limits {
        limit.limit = 0;
    }
    let mut sync = Sync::new(Destination::default(), Id::default());
    sync.stage(
        &keys,
        Id::new(1)?,
        &[(Category::Preferences, json!({"name":"value"}))],
        &Scrubber::new([])?,
    )?;
    assert!(sync.due(0));
    assert_eq!(sync.status().retry_at, None);
    let full = Err(Reason::Full(Resource::Storage));
    let mut waits = Vec::new();
    let mut now = 100;
    for _ in 0..12 {
        assert_eq!(sync.retry(&keys, &service, &store, now), full);
        let at = sync.status().retry_at.ok_or("no retry time")?;
        assert!(!sync.due(at - 1));
        assert!(sync.due(at));
        waits.push(at - now);
        now = at;
    }
    assert_eq!(waits[0], 5);
    assert!(waits.windows(2).all(|w| w[1] >= w[0]));
    assert!(waits.iter().all(|w| *w <= 900));
    assert_eq!(waits[11], 900);
    service.limits.clear();
    sync.retry(&keys, &service, &store, now)?;
    assert_eq!(sync.status().retry_at, None);
    assert!(!sync.due(now));
    sync.stage(
        &keys,
        Id::new(2)?,
        &[(Category::Preferences, json!({"name":"value"}))],
        &Scrubber::new([])?,
    )?;
    let mut stale = Sync::new(Destination::default(), Id::default());
    stale.stage(
        &keys,
        Id::new(3)?,
        &[(Category::Preferences, json!({"name":"other"}))],
        &Scrubber::new([])?,
    )?;
    assert_eq!(stale.retry(&keys, &service, &store, 5), Err(Reason::Stale));
    assert_eq!(stale.status().retry_at, None);
    Ok(())
}

#[test]
fn offline_edits_merge_by_field_and_hold_conflicts() {
    let base = [(
        Category::Preferences,
        json!({"name":"base","theme":"light","language":"en"}),
    )];
    let ours = [(
        Category::Preferences,
        json!({"name":"base","theme":"dark","language":"en"}),
    )];
    let theirs = [(
        Category::Preferences,
        json!({"name":"base","theme":"light","language":"vi"}),
    )];
    let merged = merge(&base, &ours, &theirs);
    assert_eq!(merged.conflicts, []);
    assert_eq!(
        merged.snapshot,
        [(
            Category::Preferences,
            json!({"name":"base","theme":"dark","language":"vi"})
        )]
    );
    let clash = [(
        Category::Preferences,
        json!({"name":"base","theme":"solar","language":"vi"}),
    )];
    let held = merge(&base, &ours, &clash);
    assert_eq!(
        held.conflicts,
        [Conflict {
            category: Category::Preferences,
            field: "theme".into(),
            ours: Some(json!("dark")),
            theirs: Some(json!("solar")),
        }]
    );
    assert_eq!(held.snapshot[0].1["theme"], "light");
    assert_eq!(held.snapshot[0].1["language"], "vi");
    let removed = [(
        Category::Preferences,
        json!({"name":"base","language":"vi"}),
    )];
    let deleted = merge(&base, &ours, &removed);
    assert_eq!(deleted.conflicts.len(), 1);
    assert_eq!(deleted.conflicts[0].theirs, None);
    assert_eq!(deleted.snapshot[0].1["theme"], "light");
    let added = merge(
        &base,
        &[
            (Category::Preferences, ours[0].1.clone()),
            (Category::Tools, json!({"name":"editor"})),
        ],
        &[
            (Category::Preferences, base[0].1.clone()),
            (Category::Skills, json!({"name":"review"})),
        ],
    );
    assert_eq!(added.conflicts, []);
    assert_eq!(added.snapshot.len(), 3);
}

#[test]
fn stale_publish_rebases_onto_the_remote_copy() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let pin = keys.pin();
    let store = Store::create(
        &dir.path().join("copies"),
        Destination::default(),
        Id::default(),
    )?;
    let scrub = Scrubber::new([])?;
    let service = Service::default();
    let edit = |theme: &str, language: &str| {
        [(
            Category::Preferences,
            json!({"name":"w","theme":theme,"language":language}),
        )]
    };
    let mut online = Sync::new(Destination::default(), Id::default());
    online.stage(&keys, Id::new(1)?, &edit("light", "en"), &scrub)?;
    online.retry(&keys, &service, &store, 10)?;
    let first = store.read(Id::new(1)?)?;
    let mut offline = Sync::new(Destination::default(), Id::default());
    offline.observe(&keys, (Id::new(1)?, &first), 11)?;
    offline.stage(&keys, Id::new(6)?, &edit("dark", "en"), &scrub)?;
    online.stage(&keys, Id::new(2)?, &edit("light", "vi"), &scrub)?;
    online.retry(&keys, &service, &store, 20)?;
    assert_eq!(
        offline.retry(&keys, &service, &store, 21),
        Err(Reason::Stale)
    );
    let second = store.read(Id::new(2)?)?;
    let held = offline.rebase(&keys, &kit, Some(&first), (Id::new(2)?, &second))?;
    assert_eq!(held, []);
    offline.retry(&keys, &service, &store, 22)?;
    let third = store.read(Id::new(6)?)?;
    let landed: Vec<(Category, serde_json::Value)> =
        serde_json::from_slice(&pin.open(&kit, 3, &third)?)?;
    assert_eq!(landed[0].1["theme"], "dark");
    assert_eq!(landed[0].1["language"], "vi");
    assert_eq!(offline.last(), Some((3, 22)));
    let mut clash = Sync::new(Destination::default(), Id::default());
    clash.observe(&keys, (Id::new(2)?, &second), 23)?;
    clash.stage(&keys, Id::new(7)?, &edit("solar", "vi"), &scrub)?;
    let conflicts = clash.rebase(&keys, &kit, Some(&second), (Id::new(6)?, &third))?;
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].field, "theme");
    assert_eq!(clash.stalled, Some(Reason::Conflict));
    assert_eq!(clash.status().pending, 1);
    assert_eq!(clash.retry(&keys, &service, &store, 30), Err(Reason::Stale));
    assert!(store.read(Id::new(7)?).is_err());
    Ok(())
}

#[test]
fn legacy_sync_state_is_reencrypted_once_on_resume() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let owner = Custody::new(Id::default(), kit.public());
    let pin = owner.pin();
    let mut sync = Sync::new(Destination::default(), Id::default());
    sync.stage(
        &owner,
        Id::new(4)?,
        &[(Category::Preferences, json!({"name":"saved"}))],
        &Scrubber::new([])?,
    )?;
    let state = dir.path().join("sync");
    std::fs::write(
        &state,
        owner.legacy_protect_local(&serde_json::to_vec(&sync)?)?,
    )?;
    let mut upgraded = Custody::from_vault(pin, &owner.legacy_vault_record()?)?;
    let resumed = Sync::resume(
        &upgraded,
        &state,
        Destination::default(),
        SyncPolicy::default(),
    )?;
    assert_eq!(resumed.status().pending, 1);
    assert_eq!(resumed.pending_bytes(), sync.pending_bytes());
    upgraded.retire_legacy();
    let again = Sync::resume(
        &upgraded,
        &state,
        Destination::default(),
        SyncPolicy::default(),
    )?;
    assert_eq!(again.pending_bytes(), sync.pending_bytes());
    Ok(())
}

#[test]
fn held_conflicts_resolve_by_explicit_field_choice() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let pin = keys.pin();
    let store = Store::create(
        &dir.path().join("copies"),
        Destination::default(),
        Id::default(),
    )?;
    let scrub = Scrubber::new([])?;
    let service = Service::default();
    let edit = |theme: &str, language: &str| {
        [(
            Category::Preferences,
            json!({"name":"w","theme":theme,"language":language}),
        )]
    };
    let mut online = Sync::new(Destination::default(), Id::default());
    online.stage(&keys, Id::new(1)?, &edit("light", "en"), &scrub)?;
    online.retry(&keys, &service, &store, 10)?;
    let first = store.read(Id::new(1)?)?;
    let mut offline = Sync::new(Destination::default(), Id::default());
    offline.observe(&keys, (Id::new(1)?, &first), 11)?;
    assert_eq!(offline.base_copy(), Some(Id::new(1)?));
    offline.stage(&keys, Id::new(6)?, &edit("solar", "en"), &scrub)?;
    online.stage(&keys, Id::new(2)?, &edit("dark", "vi"), &scrub)?;
    online.retry(&keys, &service, &store, 20)?;
    let second = store.read(Id::new(2)?)?;
    let held = offline.rebase(&keys, &kit, Some(&first), (Id::new(2)?, &second))?;
    assert_eq!(held.len(), 1);
    let theme = |side| Choice {
        category: Category::Preferences,
        field: "theme".into(),
        side,
    };
    assert_eq!(
        offline.resolve(&keys, &kit, Some(&first), (Id::new(2)?, &second), &[]),
        Err(Reason::Conflict)
    );
    let stray = Choice {
        category: Category::Tools,
        field: "x".into(),
        side: Side::Ours,
    };
    assert_eq!(
        offline.resolve(
            &keys,
            &kit,
            Some(&first),
            (Id::new(2)?, &second),
            &[theme(Side::Ours), stray]
        ),
        Err(Reason::Conflict)
    );
    assert_eq!(offline.stalled, Some(Reason::Conflict));
    offline.resolve(
        &keys,
        &kit,
        Some(&first),
        (Id::new(2)?, &second),
        &[theme(Side::Ours)],
    )?;
    assert_eq!(offline.stalled, None);
    assert!(offline.conflicts().is_empty());
    offline.retry(&keys, &service, &store, 30)?;
    let landed: Vec<(Category, serde_json::Value)> =
        serde_json::from_slice(&pin.open(&kit, 3, &store.read(Id::new(6)?)?)?)?;
    assert_eq!(landed[0].1["theme"], "solar");
    assert_eq!(landed[0].1["language"], "vi");
    Ok(())
}
