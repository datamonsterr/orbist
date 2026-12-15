#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{fs, os::unix::process::ExitStatusExt, process::Command};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_protocol::LocalRequest;
use support::{Client, agent, coordinator};

#[test]
fn mask_join_failures() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("home");
    let bin = agent(dir.path(), "exit 1");
    let (_home, printed) = coordinator(&state, dir.path(), &["--offer", "box=worker"]);
    let token = printed
        .iter()
        .find_map(|line| line.strip_prefix("offer box "))
        .unwrap();
    let mut client = Client::connect(&state);
    let join = |credential: &str| {
        Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
            .args([
                "worker",
                "--node",
                "loopback",
                "--name",
                "box",
                "--tailnet",
                "acme",
                "--once",
                "--join",
                credential,
                "--state",
            ])
            .arg(dir.path().join("box"))
            .arg("--confine-programs")
            .arg(&bin)
            .output()
            .unwrap()
    };

    let mut malformed: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token).unwrap()).unwrap();
    malformed["role"] = token.into();
    let broken = URL_SAFE_NO_PAD.encode(malformed.to_string());
    let failure = join(&broken);
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("invalid pairing token"));
    assert_eq!(client.view_after(&LocalRequest::View).machines, []);
    for bytes in [&failure.stdout, &failure.stderr] {
        let log = String::from_utf8_lossy(bytes);
        assert!(!log.contains("enrolled") && !log.contains("ready"));
        assert!(!log.contains(token) && !log.contains(&broken));
    }

    fs::write(bin.join("claude"), "#!/bin/sh\nkill -TERM \"$PPID\"\n").unwrap();
    let interrupted = join(token);
    assert!(interrupted.status.signal().is_some());
    assert_eq!(client.view_after(&LocalRequest::View).machines, []);
    for bytes in [&interrupted.stdout, &interrupted.stderr] {
        let log = String::from_utf8_lossy(bytes);
        assert!(!log.contains("enrolled") && !log.contains("ready") && !log.contains(token));
    }

    agent(dir.path(), "exit 1");
    let retry = join(token);
    assert!(retry.status.success());
    assert!(String::from_utf8_lossy(&retry.stdout).contains("enrolled"));
    let view = client.view_after(&LocalRequest::View);
    assert_eq!(view.machines.len(), 1);
    assert_eq!(view.machines[0].drivers, ["claude 9.9"]);
}
