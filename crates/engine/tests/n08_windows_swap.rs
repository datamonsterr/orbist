#![cfg(windows)]

use std::{
    env, fs,
    io::{self, Read},
    process::{Command, Stdio},
};

use minisign::{KeyAlgorithm, KeyPair};
use orbist_engine::execution::{InstallStep, ReleaseHost, UpdateHost};

#[test]
fn running_copy() {
    orbist_trace::skip!("Child holds the temporary executable open until the parent closes stdin");
    if env::var_os("ORBIST_SWAP_FIXTURE_CHILD").is_some() {
        io::stdin().read_to_end(&mut Vec::new()).unwrap();
    }
}

#[test]
fn replace_and_restore_running_windows_executable() {
    orbist_trace::skip!("Only the copied test harness in a temporary directory is moved");
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("orbist.exe");
    let original = fs::copy(env::current_exe().unwrap(), &program).unwrap();
    let key = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap();
    let mut host = ReleaseHost::new(&program, &key.pk.to_base64()).unwrap();
    fs::write(directory.path().join("orbist.exe.staged"), b"candidate").unwrap();
    let mut child = Command::new(&program)
        .args(["--exact", "running_copy"])
        .env("ORBIST_SWAP_FIXTURE_CHILD", "1")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let swap = host.apply("0.2.0", InstallStep::Swap);
    let replaced = fs::read(&program).is_ok_and(|contents| contents == b"candidate");
    let restored = host.restore("0.1.0");
    let active = child.try_wait().unwrap().is_none();
    assert!(child.wait().unwrap().success());
    assert!(active);
    swap.unwrap();
    assert!(replaced && restored);
    assert_eq!(fs::metadata(&program).unwrap().len(), original);
}
