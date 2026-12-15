#![allow(clippy::unwrap_used)]
#[path = "support/custody.rs"]
mod support;
use orbist_engine::execution::{
    Custodian, Handle, Request, Vault, VaultError, permit, policy_revision, redeem,
};
use orbist_net::Transport;
use orbist_policy::Permission;
use orbist_protocol::Timestamp;
use secrecy::{ExposeSecret, SecretString};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use support::{ACTION, Rig, push};

#[derive(Debug, Default)]
struct Lockable(AtomicBool);

impl Vault for Lockable {
    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        if self.0.load(Ordering::Relaxed) {
            return Err(VaultError("locked".into()));
        }
        Ok(
            (matches!(name, "native/forge-token" | "external/forge-token"))
                .then(|| SecretString::from("canary")),
        )
    }
    fn store(&self, _: &str, _: &SecretString) -> Result<(), VaultError> {
        Err(VaultError("readonly".into()))
    }
    fn remove(&self, _: &str) -> Result<(), VaultError> {
        Err(VaultError("readonly".into()))
    }
}

#[tokio::test(start_paused = true)]
async fn locked_vault() {
    let mut rig = Rig::new();
    let worker = rig.worker("worker", 2).await;
    let sibling = rig.worker("sibling", 3).await;
    let scratch = tempfile::tempdir().unwrap();
    let mut journal = orbist_store::Store::open(&scratch.path().join("db")).unwrap();
    permit(&mut journal, ACTION, Permission::Allow).unwrap();
    let operation = push(&worker.key(), policy_revision(&journal, ACTION).unwrap());
    let handle = |backend| Handle {
        secret: format!("{backend}/forge-token"),
        recipient: worker.key(),
        scope: "push alpha".into(),
        expires_at: Timestamp(10),
    };
    for backend in ["native", "external"] {
        let handle = handle(backend);
        let vault = Arc::new(Lockable::default());
        let mut custody = Custodian::backed_by(vault.clone());
        let mut resolve = |peer| {
            let request = Request {
                effect: "push",
                operation: &operation,
                peer,
                now: 0,
            };
            redeem(
                &journal,
                &request,
                &mut custody,
                &rig.coordinator,
                "push alpha",
                &handle,
            )
            .map(|s| s.expose_secret() == "canary")
        };
        let intended = worker.transport.local_identity();
        assert!(resolve(intended).unwrap());
        vault.0.store(true, Ordering::Relaxed);
        assert!(resolve(intended).is_err());
        vault.0.store(false, Ordering::Relaxed);
        assert!(resolve(sibling.transport.local_identity()).is_err());
        assert!(resolve(intended).unwrap());
        assert_eq!(custody.history().len(), 2);
    }
}

#[test]
fn interrupted_refresh_custody() {
    use orbist_engine::execution::{
        CustodyState, authorize_epoch, begin_refresh, finish_refresh, import_login,
        reconcile_transfer, stage_transfer, transfer_lease,
    };
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("leases");
    let mut db = orbist_store::Store::open(&path).unwrap();
    import_login(&mut db, "alice", "codex", "home", "portable").unwrap();
    begin_refresh(&mut db, "alice", "home", 1).unwrap();
    assert!(stage_transfer(&mut db, "alice", "worker", 1).is_err());
    finish_refresh(&mut db, "alice").unwrap();
    let pending = stage_transfer(&mut db, "alice", "worker", 1).unwrap();
    drop(db);
    let mut db = orbist_store::Store::open(&path).unwrap();
    assert!(reconcile_transfer(&mut db, &pending, CustodyState::Unknown).is_err());
    assert!(authorize_epoch(&db, "alice", "home", 1).is_err());
    assert!(authorize_epoch(&db, "alice", "worker", 2).is_err());
    assert!(transfer_lease(&mut db, "alice", "other", 1).is_err());
    let moved = reconcile_transfer(&mut db, &pending, CustodyState::ExclusiveTarget).unwrap();
    assert_eq!(moved.epoch, 2);
    assert!(authorize_epoch(&db, "alice", "home", 1).is_err());
    assert_eq!(authorize_epoch(&db, "alice", "worker", 2).unwrap(), moved);
    assert!(reconcile_transfer(&mut db, &pending, CustodyState::ExclusiveOrigin).is_err());
    let denied = stage_transfer(&mut db, "alice", "home", 2).unwrap();
    assert_eq!(
        reconcile_transfer(&mut db, &denied, CustodyState::ExclusiveOrigin)
            .unwrap()
            .holder,
        "worker"
    );
}
