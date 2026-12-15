use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use orbist_engine::execution::{
    LeaseError, bar_device, begin_refresh, finish_refresh, import_login, lease, login, store_lease,
    transfer_lease,
};
use orbist_headless::access::{
    Delegation, Flow, Outcome, Placement, RemoteLogin, current, reconcile, revoke, transfer,
};
use orbist_store::Store;

#[test]
fn trusted_login() -> anyhow::Result<()> {
    let screen = Ed25519KeyPair::from_seed_unchecked(&[1; 32])?;
    let other = Ed25519KeyPair::from_seed_unchecked(&[2; 32])?;
    for flow in [Flow::Browser, Flow::Device] {
        let tmp = tempfile::tempdir()?;
        let mut store = Store::open(&tmp.path().join("login"))?;
        let start = || {
            RemoteLogin::new(
                flow,
                "provider",
                "alice",
                "worker",
                screen.public_key().as_ref(),
                10,
            )
        };
        let prior = screen.sign(&start()?.challenge()?);
        for (account, target, cancel, now, signer) in [
            ("bob", "worker", false, 1, &screen),
            ("alice", "other", false, 2, &screen),
            ("alice", "worker", true, 3, &screen),
            ("alice", "worker", false, 10, &screen),
            ("alice", "worker", false, 4, &other),
        ] {
            let mut attempt = start()?;
            let proof = signer.sign(&attempt.challenge()?);
            if cancel {
                attempt.cancel();
            }
            assert!(
                attempt
                    .complete(&mut store, account, target, proof.as_ref(), now)
                    .is_err()
            );
            assert!(login(&store, "alice")?.is_none());
            assert!(lease(&store, "alice")?.is_none());
            assert!(lease(&store, "bob")?.is_none());
        }
        assert!(
            start()?
                .complete(&mut store, "alice", "worker", prior.as_ref(), 5)
                .is_err()
        );
        let attempt = start()?;
        let proof = screen.sign(&attempt.challenge()?);
        let bound = attempt.complete(&mut store, "alice", "worker", proof.as_ref(), 9)?;
        assert_eq!(bound.holder, "worker");
        assert_eq!(lease(&store, "alice")?, Some(bound));
    }
    Ok(())
}

#[test]
fn delegated_access() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("delegation");
    let mut db = Store::open(&path)?;
    let holder = import_login(&mut db, "alice", "provider", "home", "rotating OAuth")?;
    let grant = Delegation::issue(&db, &holder, "worker", "task:read", 5, 12, 8)?;
    assert_eq!(
        grant.authorize(&db, "worker", "task:read", 7)?,
        Placement::DelegateUntil(8)
    );
    assert!(grant.authorize(&db, "worker", "task:write", 7).is_err());
    assert!(grant.authorize(&db, "other", "task:read", 7).is_err());
    assert!(grant.authorize(&db, "worker", "task:read", 8).is_err());
    let fallback = Delegation::issue(&db, &holder, "worker", "task:read", 5, 12, 0)?;
    assert_eq!(
        fallback.authorize(&db, "worker", "task:read", 7)?,
        Placement::AtHolder("home")
    );
    revoke(&mut db, &holder, "worker")?;
    drop(db);
    let mut db = Store::open(&path)?;
    assert!(grant.authorize(&db, "worker", "task:read", 7).is_err());
    assert!(current(&db, &holder).is_err());
    let rotated = reconcile(&mut db, "alice", holder.epoch + 1, "home")?;
    assert!(Delegation::issue(&db, &rotated, "worker", "task:read", 5, 12, 8).is_err());
    assert!(grant.authorize(&db, "worker", "task:read", 7).is_err());
    Ok(())
}

#[test]
fn single_holder() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("leases");
    let mut db = Store::open(&path)?;
    let holder = import_login(&mut db, "alice", "provider", "home", "rotating OAuth")?;
    let attempt = begin_refresh(&mut db, "alice", "home", 1)?;
    let unreachable = || -> Outcome { unreachable!() };
    assert!(transfer(&mut db, &holder, "worker", unreachable).is_err());
    finish_refresh(&mut db, &attempt)?;
    let bound = import_login(&mut db, "bob", "provider", "home", "system")?;
    assert!(transfer(&mut db, &bound, "worker", unreachable).is_err());
    let kept = transfer(&mut db, &holder, "worker", || Outcome::Unsupported)?;
    assert_eq!(kept.holder, "home");
    assert!(transfer(&mut db, &kept, "worker", || Outcome::Unknown).is_err());
    drop(db);
    let mut db = Store::open(&path)?;
    assert!(current(&db, &kept).is_err());
    assert!(reconcile(&mut db, "alice", kept.epoch + 1, "other").is_err());
    assert!(reconcile(&mut db, "alice", kept.epoch, "worker").is_err());
    let moved = reconcile(&mut db, "alice", kept.epoch + 1, "worker")?;
    assert!(moved.epoch > kept.epoch);
    current(&db, &moved)?;
    assert!(transfer(&mut db, &kept, "other", unreachable).is_err());
    let back = transfer(&mut db, &moved, "home", || Outcome::Exclusive)?;
    assert_eq!(back.holder, "home");
    assert!(current(&db, &moved).is_err());
    assert!(current(&db, &holder).is_err());
    Ok(())
}

#[test]
fn invalid_lease_changes_preserve_state() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut db = Store::open(&tmp.path().join("leases"))?;
    let mut held = import_login(&mut db, "alice", "provider", "home", "rotating OAuth")?;
    assert!(transfer_lease(&mut db, "unknown", "worker", 1).is_err());
    for target in ["", " ", "home"] {
        assert!(transfer_lease(&mut db, "alice", target, held.epoch).is_err());
    }
    current(&db, &held)?;
    held.epoch = u64::MAX;
    store_lease(&mut db, &held)?;
    assert!(transfer(&mut db, &held, "worker", || unreachable!()).is_err());
    current(&db, &held)?;
    let attempt = begin_refresh(&mut db, "alice", "home", held.epoch)?;
    bar_device(&mut db, "home")?;
    assert!(matches!(
        finish_refresh(&mut db, &attempt),
        Err(LeaseError::Revoked)
    ));
    assert!(lease(&db, "alice")?.is_some_and(|lease| lease.refreshing));
    Ok(())
}
