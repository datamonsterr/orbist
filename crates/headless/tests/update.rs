#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "../../engine/tests/support/release.rs"]
mod release;

use std::{
    fs,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

use release::{publish, script};

#[test]
fn a_scheduled_automatic_update_replaces_the_program_and_restarts_it() {
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("orbist");
    fs::copy(env!("CARGO_BIN_EXE_orbist-headless"), &program).unwrap();
    let new = script("0.2.0", 0);
    let release = publish(&new, false, false);

    let programs = directory.path().join("programs");
    fs::create_dir_all(&programs).unwrap();
    let mut child = Command::new(&program)
        .args(["coordinator", "--node", "loopback", "--name", "desk"])
        .args(["--tailnet", "acme", "--port", "0", "--state"])
        .arg(directory.path().join("state"))
        .arg("--confine-programs")
        .arg(&programs)
        .args(["--update-manifest", &release.url])
        .args(["--update-key", &release.key, "--update-automatic"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let lines: Vec<String> = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .collect();

    assert!(child.wait().unwrap().success(), "{lines:?}");
    assert!(lines.iter().any(|line| line == "orbist 0.2.0"), "{lines:?}");
    assert_eq!(fs::read_to_string(&program).unwrap(), new);
}
