#![allow(clippy::unwrap_used)]

use std::{env, fs, path::Path, process::Command};

use orbist_cloud::{Category, Custody, Destination, Id, PrivateKey};
use orbist_engine::execution::{ChildGrant, LaunchError, Scrubber, Vault, VaultError};
use orbist_engine::personal_cloud::Sync;
use secrecy::SecretString;

const CANARY: &str = "synthetic-canary-649ac2";

#[derive(Debug)]
struct LocalVault;

impl Vault for LocalVault {
    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        Ok((name == "forge").then(|| CANARY.into()))
    }

    fn store(&self, _: &str, _: &SecretString) -> Result<(), VaultError> {
        unreachable!()
    }

    fn remove(&self, _: &str) -> Result<(), VaultError> {
        unreachable!()
    }
}

#[test]
fn probe() {
    if let Ok(value) = env::var("ORBIST_TEST_FORGE") {
        assert_eq!(value, CANARY);
        println!("tool={value}");
        eprintln!("log={value}");
    } else {
        println!("unrelated");
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn canary_boundary() {
    let program = env::current_exe().unwrap();
    let args = ["--exact", "probe", "--nocapture"];
    let grant = ChildGrant {
        program: &program,
        args: &args,
        variable: "ORBIST_TEST_FORGE",
        reference: "forge",
    };
    assert_eq!(
        grant.run(&LocalVault, &program, &["--list"]).unwrap_err(),
        LaunchError::Denied
    );
    assert_eq!(
        grant
            .run(&LocalVault, Path::new("other"), &args)
            .unwrap_err(),
        LaunchError::Denied
    );
    let result = grant.run(&LocalVault, &program, &args).unwrap();
    assert!(result.status.success());
    assert!(
        result
            .stdout
            .value()
            .as_str()
            .unwrap()
            .contains("tool=[masked]")
    );
    assert!(
        result
            .stderr
            .value()
            .as_str()
            .unwrap()
            .contains("log=[masked]")
    );
    assert!(!format!("{result:?}").contains(CANARY));
    let sibling = Command::new(&program).args(args).output().unwrap();
    assert!(sibling.status.success());
    assert!(
        String::from_utf8(sibling.stdout)
            .unwrap()
            .contains("unrelated")
    );

    let home = tempfile::tempdir().unwrap();
    let dotfile = home.path().join(".env");
    fs::write(&dotfile, format!("FORGE={CANARY}\n")).unwrap();
    let scrubber = Scrubber::new([CANARY.into()]).unwrap();
    let inventory = scrubber.text(&fs::read_to_string(dotfile).unwrap());
    let model =
        serde_json::json!({"inventory": inventory.value(), "output": result.stdout.value()});
    assert!(!model.to_string().contains(CANARY));
    let kit = PrivateKey::generate();
    let keys = Custody::new(Id::default(), kit.public());
    let mut sync = Sync::new(Destination::default(), Id::default());
    let checkpoint = serde_json::json!({"results": fs::read_to_string(home.path().join(".env")).unwrap(), "output": result.stdout.value()});
    sync.stage(
        &keys,
        Id::default(),
        &[(Category::Checkpoints, checkpoint)],
        &scrubber,
    )
    .unwrap();
    let plain = keys
        .pin()
        .open(&kit, 1, sync.pending_bytes().unwrap())
        .unwrap();
    let copy = std::str::from_utf8(&plain).unwrap();
    assert!(copy.contains("FORGE=[masked]"));
    assert!(!copy.contains(CANARY));
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init"]);
    fs::write(
        repo.path().join("inventory"),
        inventory.value().as_str().unwrap(),
    )
    .unwrap();
    git(repo.path(), &["add", "inventory"]);
    git(repo.path(), &["commit", "-m", "inventory"]);
    let history = git(repo.path(), &["log", "--all", "-p"]);
    assert!(history.contains("FORGE=[masked]"));
    assert!(!history.contains(CANARY));
}
