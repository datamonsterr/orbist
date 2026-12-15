#![allow(clippy::unwrap_used)]

use std::{env, process::Command};

use orbist_engine::execution::{ChildGrant, LaunchError, Vault, VaultError};
use secrecy::SecretString;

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
