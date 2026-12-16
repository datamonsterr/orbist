#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use orbist_protocol::{MemberHealth, StatusView};
use support::{Running, agent, scratch, start_coordinator};

const BEAT: &str = "200";

fn status(state: &Path, json: bool) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_orbist-headless"));
    command.arg("status").arg("--state").arg(state);
    if json {
        command.arg("--json");
    }
    command.output().unwrap()
}

fn view(state: &Path) -> StatusView {
    let output = status(state, true);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn until(state: &Path, name: &str, health: MemberHealth) -> StatusView {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let view = view(state);
        if view
            .members
            .iter()
            .any(|member| member.name == name && member.health == health)
        {
            return view;
        }
        assert!(Instant::now() < deadline, "{view:?}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn worker(state: &Path, programs: &Path, token: &str) -> Running {
    let child = Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
        .env("ORBIST_TEST_HEARTBEAT_MS", BEAT)
        .args(["worker", "--node", "loopback", "--name", "box"])
        .args(["--tailnet", "acme", "--join", token, "--state"])
        .arg(state)
        .arg("--confine-programs")
        .arg(programs)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    Running::from(child)
}

#[test]
fn status_follows_a_worker_through_loss_and_return() {
    let dir = scratch("fleet-status");
    let bin = agent(&dir, "exit 1");
    let state = dir.join("home");
    let mut command = Command::new(env!("CARGO_BIN_EXE_orbist-headless"));
    command.env("ORBIST_TEST_HEARTBEAT_MS", BEAT);
    let (_home, printed) =
        start_coordinator(&mut command, &state, &bin, &["--offer", "box=worker"]);
    let token = printed
        .iter()
        .find_map(|line| line.strip_prefix("offer box "))
        .unwrap()
        .to_owned();
    let box_state = dir.join("box");

    let first = worker(&box_state, &bin, &token);
    let seen = until(&state, "box", MemberHealth::Connected);
    assert_eq!(seen.members[0].name, "desk");
    let text = String::from_utf8(status(&state, false).stdout).unwrap();
    assert!(text.contains("box (worker): connected"), "{text}");

    drop(first);
    let lost = until(&state, "box", MemberHealth::Unreachable);
    let member = lost.members.iter().find(|m| m.name == "box").unwrap();
    assert!(member.last_contact_ms.is_some());
    assert!(member.last_failure.is_some());
    let text = String::from_utf8(status(&state, false).stdout).unwrap();
    assert!(
        text.contains("box (worker): unreachable, last seen "),
        "{text}"
    );
    assert!(text.contains("recovery:"), "{text}");

    let _second = worker(&box_state, &bin, &token);
    until(&state, "box", MemberHealth::Connected);
}

#[test]
fn status_without_a_coordinator_names_the_state_directory() {
    let dir = scratch("fleet-status-none");
    let state = dir.join("nobody");
    let output = status(&state, false);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    let shown = state.display().to_string();
    assert!(
        message.contains(&format!("no coordinator is running at {shown}")),
        "{message}"
    );
    assert!(
        message.contains("orbist --headless coordinator --state"),
        "{message}"
    );
    assert!(!message.contains("os error"), "{message}");
    assert!(!state.exists());
}
