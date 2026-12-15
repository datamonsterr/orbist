#[path = "support/identity.rs"]
mod identity;

#[path = "support/cloud.rs"]
mod cloud;
use cloud::PlatformLog;
use orbist_cloud::*;
use orbist_engine::{
    execution::{self, Scrubber},
    personal_cloud::*,
};
use serde_json::json;
use std::fs;

type Test = Result<(), Box<dyn std::error::Error>>;

#[test]
fn discovery_only() -> Test {
    let new = PrivateKey::generate();
    let owner = PrivateKey::generate();
    let view = Profile::default()
        .sign_in(
            SignIn::Provider(Issuer::GitHub),
            &identity::Identity,
            "orbist",
            5,
        )?
        .ok_or("missing discovery")?;
    assert_eq!(view.locked, [Id::default(), Id::new(2)?]);
    for workspace in view.locked {
        let keys = Custody::new(workspace, owner.public());
        let copy = keys.seal(1, 0, b"private project")?;
        assert!(keys.pin().open(&new, 1, &copy).is_err());
        assert!(matches!(keys.lease(new.public(), 1), Err(Reason::Denied)));
        assert!(
            SyncPolicy::default()
                .wrap_secret(
                    SecretConsent {
                        workspace,
                        destination: Destination::default(),
                        recipient: new.public(),
                        reference: Id::default()
                    },
                    &"integration".into()
                )
                .is_err()
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn approve_key() -> Test {
    use orbist_mobile::outbox::{Authority, Grants};
    for approver in ["desktop", "trusted-phone"] {
        let mut home = Authority::new("selected", 1)?;
        home.enroll(
            approver,
            Grants {
                approve_role: Some("Worker".into()),
                ..Grants::default()
            },
        )?;
        home.enroll("ordinary", Grants::default())?;
        let target = PrivateKey::generate();
        let kit = PrivateKey::generate();
        let mut keys = Custody::new(Id::default(), kit.public());
        let other = Custody::new(Id::new(2)?, kit.public());
        let key = serde_json::to_string(&target.public())?;
        let expired = home.challenge(&key, "Worker", "new", 5)?;
        assert!(home.approve(approver, &expired, true, 5).is_err());
        let request = home.challenge(&key, "Worker", "new", 10)?;
        let mut swapped = request.clone();
        swapped.public_key = serde_json::to_string(&kit.public())?;
        assert!(home.approve(approver, &swapped, true, 6).is_err());
        assert!(home.approve("ordinary", &request, true, 6).is_err());
        assert!(keys.lease(target.public(), 1).is_err());
        home.approve(approver, &request, true, 7)?;
        keys.authorize(serde_json::from_str(&request.public_key)?)?;
        assert!(home.approve(approver, &request, true, 8).is_err());
        assert_eq!(
            &*keys
                .pin()
                .open(&target, 1, &keys.seal(1, 0, b"selected")?)?,
            b"selected"
        );
        assert!(
            other
                .pin()
                .open(&target, 1, &other.seal(1, 0, b"other")?)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn lost_devices() -> Test {
    let dir = tempfile::tempdir()?;
    let account = PrivateKey::generate();
    let isolated = PrivateKey::generate();
    let mut copies = Vec::new();
    for n in 1..=3 {
        let mut keys = Custody::new(Id::new(n)?, account.public());
        if n == 3 {
            keys.isolate(&account, &isolated)?;
        }
        let source = dir.path().join(format!("provider-{n}"));
        fs::write(&source, keys.seal(1, 0, &[u8::try_from(n)?])?)?;
        copies.push((keys.pin(), source));
    }
    let kits = [account.offline_kit(), isolated.offline_kit()];
    drop((account, isolated));
    let account = PrivateKey::from_vault(&kits[0][..])?;
    for (i, (pin, source)) in copies.into_iter().enumerate() {
        let bytes = fs::read(source)?;
        let path = dir.path().join(format!("new-{i}"));
        let mut host = Recovery::new(path.clone(), pin);
        let isolated;
        let proof = if i == 2 {
            assert!(Confirmed::verified(pin, &account, 1, 10, &bytes).is_err());
            assert!(!path.exists());
            isolated = PrivateKey::from_vault(&kits[1][..])?;
            &isolated
        } else {
            &account
        };
        let copy = Confirmed::verified(pin, proof, 1, 10, &bytes)?;
        let preview = host.preview_restore(&copy, proof, 12)?;
        assert_eq!(host.confirm_restore(preview.id, proof, 13)?, 1);
        assert_eq!(fs::read(path)?, [u8::try_from(i)? + 1]);
    }
    Ok(())
}

#[test]
fn atomic_restore() -> Test {
    let source = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let path = source.path().join("verified");
    fs::write(&path, keys.seal(1, 0, b"new revision")?)?;
    let bytes = fs::read(&path)?;
    for dirty in [false, true] {
        let device = tempfile::tempdir()?;
        let target = device.path().join("local");
        if dirty {
            fs::write(&target, b"old revision")?;
        }
        let restart = || Recovery::new(target.clone(), keys.pin());
        let mut host = restart();
        assert!(Confirmed::verified(keys.pin(), &kit, 1, 1, &bytes[..bytes.len() - 1]).is_err());
        let copy = Confirmed::verified(keys.pin(), &kit, 1, 1, &bytes)?;
        let first = host.preview_restore(&copy, &kit, 2)?;
        drop(host);
        let mut host = restart();
        assert!(host.confirm_restore(first.id, &kit, 3).is_err());
        assert_eq!(
            fs::read(&target).ok(),
            dirty.then(|| b"old revision".to_vec())
        );
        let second = host.preview_restore(&copy, &kit, 4)?;
        host.confirm_restore(second.id, &kit, 5)?;
        drop(host);
        let mut host = restart();
        assert!(host.confirm_restore(second.id, &kit, 6).is_err());
        assert_eq!(fs::read(&target)?, b"new revision");
        if dirty {
            assert_eq!(fs::read(host.rollback_path())?, b"old revision");
        }
        assert_eq!(fs::read(&path)?, bytes);
    }
    Ok(())
}

#[test]
fn confirmed_copy() -> Test {
    let dir = tempfile::tempdir()?;
    let workspace = Id::default();
    let reader = PrivateKey::generate();
    let keys = Custody::new(workspace, reader.public());
    let mut remote = OrbistManaged::new(Id::new(2)?);
    remote.provision(&Plan::free(), &mut PlatformLog::default())?;
    let dest = remote.destination();
    let path = dir.path().join("remote");
    let journal = dir.path().join("worker");
    let store = Store::create(&path, dest, workspace)?;
    let peer = Store::create(&dir.path().join("peer"), Destination::default(), workspace)?;
    let mut healthy = Sync::new(Destination::default(), workspace);
    let mut sync = Sync::new(dest, workspace);
    let scrub = Scrubber::new([])?;
    for n in 1..=2 {
        let source = [(Category::History, json!({"name":"private-result","time":n}))];
        for s in [&mut sync, &mut healthy] {
            s.stage(&keys, Id::new(n)?, &source, &scrub)?;
        }
        healthy.retry(&keys, &Local::default(), &peer, n * 10)?;
        if n == 1 {
            sync.retry(&keys, &remote, &store, 10)?;
        }
    }
    sync.save(&keys, &journal)?;
    sync.retry(&keys, &remote, &store, 20)?;
    drop((sync, store));
    let store = Store::open(&path, dest, workspace)?;
    let mut sync = Sync::resume(&keys, &journal, dest, SyncPolicy::default())?;
    let sealed = store.read(Id::new(2)?)?;
    assert_eq!(sync.pending_bytes(), Some(sealed.as_slice()));
    assert!(!sealed.windows(14).any(|w| w == b"private-result"));
    let ledger = Ledger::memory()?;
    ledger.publish(Id::new(10)?, Resource::Storage.limit(), 0)?;
    remote.refresh(&ledger)?;
    let full = Reason::Full(Resource::Storage);
    assert_eq!(sync.retry(&keys, &remote, &store, 21), Err(full));
    sync.save(&keys, &journal)?;
    drop(sync);
    let mut sync = Sync::resume(&keys, &journal, dest, SyncPolicy::default())?;
    let status = sync.status();
    assert_eq!(
        (status.last, status.stalled, status.pending),
        (Some((1, 10)), Some(full), 1)
    );
    assert_eq!(healthy.last(), Some((2, 20)));
    ledger.prune(Id::new(10)?)?;
    remote.refresh(&ledger)?;
    sync.retry(&keys, &remote, &store, 30)?;
    assert_eq!(
        (sync.last(), sync.stalled, sync.status().pending),
        (Some((2, 30)), None, 0)
    );
    assert_eq!(store.read(Id::new(2)?)?, sealed);
    assert_eq!(
        keys.pin().open(&reader, 2, &sealed)?,
        keys.pin().open(&reader, 2, &peer.read(Id::new(2)?)?)?
    );
    Ok(())
}

#[test]
fn offline_merge() -> Test {
    let dir = tempfile::tempdir()?;
    let open = |name: &str| orbist_store::Store::open(&dir.path().join(name));
    let mut a = open("a")?;
    let mut b = open("b")?;
    for db in [&mut a, &mut b] {
        for (field, value) in [
            ("theme", "light"),
            ("editor", "vi"),
            ("scope", "read"),
            ("file", "draft"),
            ("value", "old"),
        ] {
            execution::edit_setting(db, field, 0, value)?;
        }
    }
    for (field, value) in [
        ("theme", "dark"),
        ("scope", "none"),
        ("file", "null"),
        ("value", "left"),
    ] {
        execution::edit_setting(&mut a, field, 1, value)?;
    }
    for (field, value) in [
        ("editor", "nano"),
        ("scope", "admin"),
        ("file", "keep"),
        ("value", "right"),
    ] {
        execution::edit_setting(&mut b, field, 1, value)?;
    }
    for field in ["editor", "scope", "file", "value"] {
        let edit = execution::setting(&b, field)?;
        execution::edit_setting(
            &mut a,
            field,
            edit.revision - 1,
            &edit.value.ok_or("missing edit")?,
        )?;
    }
    drop(a);
    let home = open("a")?;
    for (field, value) in [("theme", "dark"), ("editor", "nano")] {
        assert_eq!(
            execution::pending_setting(&home, field)?
                .ok_or("held")?
                .value,
            value
        );
    }
    for (field, values) in [
        ("scope", ["none", "admin"]),
        ("file", ["null", "keep"]),
        ("value", ["left", "right"]),
    ] {
        let setting = execution::setting(&home, field)?;
        assert_eq!(setting.conflicts, values);
        assert_eq!(setting.value.as_deref(), Some(values[0]));
        assert!(execution::pending_setting(&home, field)?.is_none());
    }
    Ok(())
}

#[test]
fn revoke_before_replay() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let removed = PrivateKey::generate();
    let peer = PrivateKey::generate();
    let mut keys = Custody::new(Id::default(), kit.public());
    keys.authorize(removed.public())?;
    keys.authorize(peer.public())?;
    let former = keys.lease(removed.public(), 1)?;
    let old = keys.lease(peer.public(), 1)?;
    let op = Id::new(2)?;
    let mut queued = Sync::new(Destination::default(), Id::default());
    queued.stage(
        &keys,
        op,
        &[(Category::Policies, json!({"scope":"admin"}))],
        &Scrubber::new([])?,
    )?;
    let store = Store::create(
        &dir.path().join("home"),
        Destination::default(),
        Id::default(),
    )?;
    let epoch = keys.epoch();
    keys.revoke(removed.public())?;
    assert_eq!(keys.epoch(), epoch + 1);
    let keys = Custody::from_vault(keys.pin(), &keys.vault_record()?)?;
    assert_eq!(
        queued.retry(&keys, &Local::default(), &store, 3),
        Err(Reason::Stale)
    );
    assert!(store.read(op).is_err());
    assert!(keys.lease(removed.public(), 1).is_err());
    assert_eq!(keys.validate(&former, 1), Err(Reason::Stale));
    assert_eq!(keys.validate(&old, 1), Err(Reason::Stale));
    let current = keys.lease(peer.public(), 1)?;
    assert_eq!(keys.validate(&current, 2), Err(Reason::Stale));
    keys.validate(&current, 1)?;
    let mut fresh = Sync::new(Destination::default(), Id::default());
    fresh.stage(
        &keys,
        op,
        &[(Category::Policies, json!({"scope":"read"}))],
        &Scrubber::new([])?,
    )?;
    fresh.policy.excluded.insert(Category::Policies);
    assert_eq!(
        fresh.retry(&keys, &Local::default(), &store, 4),
        Err(Reason::Denied)
    );
    assert!(store.read(op).is_err());
    fresh.policy.excluded.clear();
    fresh.retry(&keys, &Local::default(), &store, 5)?;
    let copy = store.read(op)?;
    keys.pin().open(&peer, 1, &copy)?;
    assert!(keys.pin().open(&removed, 1, &copy).is_err());
    Ok(())
}

#[test]
fn network_modes() -> Test {
    let dir = tempfile::tempdir()?;
    let keys = Custody::new(Id::default(), PrivateKey::generate().public());
    let mut log = PlatformLog::default();
    let mut traffic = Vec::new();
    for kind in [ProviderKind::OrbistManaged, ProviderKind::Docker] {
        let dest = Destination {
            kind,
            instance: Id::default(),
        };
        let mut provider = Service::new(dest);
        provider.provision(&Plan::free(), &mut log)?;
        let store = Store::create(&dir.path().join(format!("{kind:?}")), dest, Id::default())?;
        let mut queue = Sync::new(dest, Id::default());
        queue.stage(
            &keys,
            Id::default(),
            &[(Category::History, json!({"name":"queued"}))],
            &Scrubber::new([])?,
        )?;
        queue.policy.network = NetworkMode::Offline;
        assert_eq!(
            queue.retry(&keys, &provider, &store, 1),
            Err(Reason::Offline)
        );
        assert!(store.read(Id::default()).is_err());
        queue.policy.network = NetworkMode::Privacy;
        let result = queue.retry(&keys, &provider, &store, 2);
        if kind == ProviderKind::Docker {
            result?;
            store.read(Id::default())?;
        } else {
            assert_eq!(result, Err(Reason::Denied));
            assert!(store.read(Id::default()).is_err());
        }
    }
    for mode in [NetworkMode::Privacy, NetworkMode::Offline] {
        traffic.clear();
        for endpoint in ProviderKind::ALL {
            for capability in Capability::ALL {
                let sent = mode.send(endpoint, || {
                    traffic.push((endpoint, capability));
                    Ok(())
                });
                assert_eq!(
                    sent.is_ok(),
                    mode == NetworkMode::Privacy && endpoint != ProviderKind::OrbistManaged
                );
            }
        }
        if mode == NetworkMode::Offline {
            assert_eq!(traffic, vec![]);
        } else {
            assert_eq!(traffic.len(), 3 * Capability::ALL.len());
        }
    }
    Ok(())
}

#[cfg(unix)]
use orbist_mobile::outbox::{Action as Mobile, Authority, Grants, Outbox, Refusal, Status};

#[cfg(unix)]
#[test]
fn mobile_outbox() -> anyhow::Result<()> {
    for device in ["ios", "android"] {
        let dir = tempfile::tempdir()?;
        let standby = tempfile::tempdir()?;
        let path = standby.path().join("receipts");
        let open = || Outbox::open(dir.path(), "work", device, &[7; 32]);
        let mut phone = open()?;
        let mut home = Authority::new("work", 1)?;
        home.enroll(device, Grants::default())?;
        home.schedule("daily", 1, "8")?;
        phone.cache(vec!["private task".into()])?;
        phone.queue("ask", Mobile::Ask("build".into()))?;
        phone.queue(
            "schedule",
            Mobile::Schedule {
                id: "daily".into(),
                revision: 1,
                value: "9".into(),
            },
        )?;
        for (id, expires) in [("valid", 20), ("old", 10), ("changed", 20)] {
            home.decision(id, 1, expires)?;
            phone.queue(
                id,
                Mobile::Decision {
                    id: id.into(),
                    revision: 1,
                    reply: "yes".into(),
                },
            )?;
        }
        home.decision("changed", 2, 20)?;
        drop(phone);
        let mut phone = open()?;
        assert_eq!(phone.history(), ["private task"]);
        assert!(
            home.replay(&mut [&mut phone], 1, 10, |db| {
                fs::write(&path, serde_json::to_vec(db)?)?;
                anyhow::bail!("lost receipt")
            })
            .is_err()
        );
        assert_eq!(phone.status("valid"), Some(Status::Pending));
        let mut next: Authority = serde_json::from_slice(&fs::read(&path)?)?;
        next.promote(2)?;
        for t in [21, 22] {
            next.replay(&mut [&mut phone], 2, t, |_| Ok(()))?;
            assert_eq!(next.applied().count(), 3);
            assert_eq!(next.schedule_value("daily"), Some("9"));
            for id in ["ask", "schedule", "valid"] {
                assert_eq!(phone.status(id), Some(Status::Applied));
            }
            assert_eq!(phone.status("old"), Some(Status::Refused(Refusal::Expired)));
            assert_eq!(
                phone.status("changed"),
                Some(Status::Refused(Refusal::Superseded))
            );
        }
        assert!(home.replay(&mut [&mut phone], 1, 23, |_| Ok(())).is_err());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn all_asleep() -> anyhow::Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let mut phone = Outbox::open(a.path(), "work", "owner", &[2; 32])?;
    let mut lost = Outbox::open(b.path(), "work", "lost", &[1; 32])?;
    let mut home = Authority::new("work", 1)?;
    home.enroll(
        "owner",
        Grants {
            manage_devices: true,
            ..Grants::default()
        },
    )?;
    home.enroll("lost", Grants::default())?;
    home.set_wake_supported("desk", true)?;
    lost.queue("notify", Mobile::NotifyOnReturn("desk".into()))?;
    home.replay(&mut [&mut lost], 1, 1, |_| Ok(()))?;
    lost.queue("late", Mobile::Ask("run".into()))?;
    phone.queue("remove", Mobile::Revoke("lost".into()))?;
    for host in ["desk", "unsupported"] {
        phone.queue(host, Mobile::Wake(host.into()))?;
    }
    for id in ["a", "b"] {
        phone.queue(id, Mobile::NotifyOnReturn("desk".into()))?;
    }
    assert_eq!(phone.status("desk"), Some(Status::Pending));
    home.replay(&mut [&mut lost, &mut phone], 1, 20, |_| Ok(()))?;
    assert_eq!(
        lost.status("late"),
        Some(Status::Refused(Refusal::Unauthorized))
    );
    assert_eq!(
        phone.status("unsupported"),
        Some(Status::Refused(Refusal::WakeUnavailable))
    );
    assert_eq!(phone.status("desk"), Some(Status::Applied));
    assert_eq!(home.return_alerts("desk"), ["owner"]);
    assert_eq!(home.return_alerts("desk"), Vec::<String>::new());
    Ok(())
}
