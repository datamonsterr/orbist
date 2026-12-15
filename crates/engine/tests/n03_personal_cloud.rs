#![allow(clippy::unwrap_used)]

use std::{env, process::Command};

use orbist_engine::execution::{ChildGrant, LaunchError};

#[derive(Debug)]
struct ExternalVault(Option<SecretString>);

impl Vault for ExternalVault {
    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        assert_eq!(name, "build");
        self.0
            .clone()
            .map(Some)
            .ok_or_else(|| VaultError("private backend error".into()))
    }

    fn store(&self, _: &str, _: &SecretString) -> Result<(), VaultError> {
        unreachable!()
    }

    fn remove(&self, _: &str) -> Result<(), VaultError> {
        unreachable!()
    }
}

#[test]
fn dependent() {
    if let Ok(value) = env::var("ORBIST_TEST_BUILD") {
        println!("received={value}");
    }
}

#[test]
fn locked_vault() {
    let program = env::current_exe().unwrap();
    let args = ["--exact", "dependent", "--nocapture"];
    let grant = ChildGrant {
        program: &program,
        args: &args,
        variable: "ORBIST_TEST_BUILD",
        reference: "build",
    };
    let mut vault = ExternalVault(None);
    assert_eq!(
        grant.run(&vault, &program, &args).unwrap_err(),
        LaunchError::WaitingForVault
    );
    let sibling = Command::new(&program).args(args).output().unwrap();
    assert!(sibling.status.success());
    assert!(
        !String::from_utf8(sibling.stdout)
            .unwrap()
            .contains("received=")
    );
    vault.0 = Some("fresh-token".into());
    let result = grant.run(&vault, &program, &args).unwrap();
    assert!(result.status.success());
    assert!(
        result
            .stdout
            .value()
            .as_str()
            .unwrap()
            .contains("received=[masked]")
    );
    vault.0 = None;
    assert_eq!(
        grant.run(&vault, &program, &args).unwrap_err(),
        LaunchError::WaitingForVault
    );
}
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
async fn relock_after_disclosure() {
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
