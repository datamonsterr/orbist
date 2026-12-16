#[path = "support/home.rs"]
mod home;
#[path = "support/setup.rs"]
mod setup;
use orbist_engine::{execution::*, setup::*, work};
use orbist_headless::access::{
    Delegation, Outcome, Placement, current, reconcile, revoke, transfer,
};
use orbist_store::Store;

#[test]
fn delegate_scope() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut owner = Store::open(&dir.path().join("owner"))?;
    let worker = Store::open(&dir.path().join("worker"))?;
    let held = import_login(&mut owner, "alice", "provider", "home", "rotating OAuth")?;
    for (expiry, placement) in [
        (8, Placement::DelegateUntil(8)),
        (12, Placement::DelegateUntil(10)),
        (0, Placement::AtHolder("home")),
    ] {
        let grant = Delegation::issue(&owner, &held, "worker", "read", 2, 10, expiry)?;
        assert_eq!(grant.authorize(&owner, "worker", "read", 4)?, placement);
        assert!(grant.authorize(&owner, "worker", "write", 4).is_err());
        assert!(
            grant
                .authorize(&owner, "worker", "read", if expiry == 8 { 8 } else { 10 })
                .is_err()
        );
        assert!(login(&worker, "alice")?.is_none());
    }
    Ok(())
}

#[test]
fn idle_lease() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("authority");
    let mut db = Store::open(&path)?;
    let held = import_login(&mut db, "alice", "provider", "home", "rotating OAuth")?;
    let mut effects = Vec::new();
    let original = begin_refresh(&mut db, "alice", "home", held.epoch)?;
    for worker in ["a", "b"] {
        assert!(
            transfer(&mut db, &held, worker, || {
                effects.push(worker);
                Outcome::Exclusive
            })
            .is_err()
        );
    }
    finish_refresh(&mut db, &original)?;
    let winner = transfer(&mut db, &held, "b", || {
        effects.push("b");
        Outcome::Exclusive
    })?;
    drop(db);
    let mut db = Store::open(&path)?;
    assert!(
        transfer(&mut db, &held, "a", || {
            effects.push("a");
            Outcome::Exclusive
        })
        .is_err()
    );
    assert_eq!(effects, ["b"]);
    assert_eq!(winner.epoch, held.epoch + 1);
    assert!(begin_refresh(&mut db, "alice", "home", held.epoch).is_err());
    assert!(current(&db, &held).is_err());
    let attempt = begin_refresh(&mut db, "alice", "b", winner.epoch)?;
    assert!(finish_refresh(&mut db, &original).is_err());
    finish_refresh(&mut db, &attempt)?;
    current(&db, &winner)?;
    Ok(())
}

#[test]
fn refresh_replay_after_restart() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("authority");
    let mut db = Store::open(&path)?;
    let held = import_login(&mut db, "alice", "provider", "home", "rotating OAuth")?;
    let first = begin_refresh(&mut db, "alice", "home", held.epoch)?;
    finish_refresh(&mut db, &first)?;
    assert!(finish_refresh(&mut db, &first).is_err());
    drop(db);
    let mut db = Store::open(&path)?;
    let next = begin_refresh(&mut db, "alice", "home", held.epoch)?;
    assert!(finish_refresh(&mut db, &first).is_err());
    assert!(begin_refresh(&mut db, "alice", "home", held.epoch).is_err());
    finish_refresh(&mut db, &next)?;
    current(&db, &held)?;
    Ok(())
}

#[test]
fn late_refresh_preserves_pending_custody() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("authority");
    let mut db = Store::open(&path)?;
    let held = import_login(&mut db, "alice", "provider", "home", "rotating OAuth")?;
    let attempt = begin_refresh(&mut db, "alice", "home", held.epoch)?;
    finish_refresh(&mut db, &attempt)?;
    assert!(transfer(&mut db, &held, "worker", || Outcome::Unknown).is_err());
    drop(db);
    let mut db = Store::open(&path)?;
    let pending = lease(&db, "alice")?.ok_or(LeaseError::Unknown)?;
    assert!(finish_refresh(&mut db, &attempt).is_err());
    assert!(begin_refresh(&mut db, "alice", "", pending.epoch).is_err());
    assert!(transfer_lease(&mut db, "alice", "other", pending.epoch).is_err());
    assert_eq!(lease(&db, "alice")?, Some(pending.clone()));
    let resolved = reconcile(&mut db, "alice", pending.epoch, "worker")?;
    current(&db, &resolved)?;
    Ok(())
}

#[test]
fn unsafe_transfer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("authority");
    let mut db = Store::open(&path)?;
    let bound = import_login(&mut db, "bound", "provider", "home", "system")?;
    let held = import_login(&mut db, "alice", "provider", "home", "rotating OAuth")?;
    let mut called = false;
    assert!(
        transfer(&mut db, &bound, "a", || {
            called = true;
            Outcome::Exclusive
        })
        .is_err()
    );
    assert!(!called);
    current(&db, &bound)?;
    let kept = transfer(&mut db, &held, "a", || Outcome::Unsupported)?;
    assert_eq!(kept.holder, "home");
    assert!(transfer(&mut db, &kept, "b", || Outcome::Unknown).is_err());
    drop(db);
    let mut db = Store::open(&path)?;
    assert!(current(&db, &kept).is_err());
    assert!(reconcile(&mut db, "alice", kept.epoch + 1, "a").is_err());
    let resolved = reconcile(&mut db, "alice", kept.epoch + 1, "b")?;
    current(&db, &resolved)?;
    assert!(current(&db, &held).is_err());
    assert!(reconcile(&mut db, "alice", kept.epoch + 1, "home").is_err());
    Ok(())
}

#[test]
fn profile_recheck() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut home = home::home(dir.path(), "home")?;
    work::grant(&mut home, "personal", "preferences")?;
    work::grant(&mut home, "task", "assignment")?;
    for (device, profile, expected) in [
        ("a", "Personal", vec!["preferences", "assignment", "read"]),
        ("b", "Worker", vec!["assignment", "read"]),
        ("c", "Restricted", vec!["read"]),
    ] {
        let mut db = Store::open(&dir.path().join(device))?;
        work::grant(&mut home, device, "read")?;
        edit_setting(&mut db, device, 0, profile)?;
        assert_eq!(payload(&db, &home, device, "task")?, expected);
        let held = import_login(&mut db, "account", "provider", "home", "rotating OAuth")?;
        let grant = Delegation::issue(&db, &held, device, "read", 1, 20, 15)?;
        grant.authorize(&db, device, "read", 2)?;
        work::revoke_grants(&mut home, device)?;
        revoke(&mut db, &held, device)?;
        let rotated = reconcile(&mut db, "account", held.epoch + 1, "home")?;
        assert!(grant.authorize(&db, device, "read", 3).is_err());
        assert!(Delegation::issue(&db, &rotated, device, "read", 3, 20, 15).is_err());
        assert!(!work::allows(&home, device, "read")?);
        assert!(
            !payload(&db, &home, device, "task")?
                .iter()
                .any(|s| s == "read")
        );
    }
    Ok(())
}

#[test]
fn dependency_scope() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let mut session = SetupSession::new(
        "install",
        TargetOs::Linux,
        &project,
        vec![setup::tool(), setup::system()],
    );
    let mut packages = setup::Packages::default();
    let mut grants = SetupGrants::local_only();
    let outcome = session.apply_all(&grants, &mut packages)?;
    assert_eq!((outcome.completed, outcome.held), (1, 1));
    assert_eq!(
        std::fs::read(project.join(".orbist/tools/fmt-2"))?,
        b"formatter"
    );
    assert!(!dir.path().join(".orbist").exists());
    assert_eq!(packages.0, vec![]);
    grants.grant_consent("host", ConsentKind::SystemPrivilege);
    session.resume(&grants, &mut packages)?;
    assert_eq!(packages.0, [("lib".into(), "1".into())]);
    Ok(())
}
