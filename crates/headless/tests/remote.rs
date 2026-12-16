#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
};

use orbist_protocol::{LocalReply, LocalRequest};
use support::{Client, agent, coordinator, scratch};

const HEADLESS: &str = env!("CARGO_BIN_EXE_orbist-headless");

struct Desk(Child);

impl Drop for Desk {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

fn run(arguments: &[&str], state: &Path, last: &[&str]) -> String {
    let output = Command::new(HEADLESS)
        .args(arguments)
        .arg("--state")
        .arg(state)
        .args(last)
        .output()
        .unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    said.trim().to_owned()
}

fn desk(state: &Path) -> (Desk, Option<String>) {
    let mut child = Command::new(HEADLESS)
        .args(["remote", "--state"])
        .arg(state)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let listening = line.starts_with("listening ").then_some(line);
    (Desk(child), listening)
}

#[test]
fn another_computer_uses_a_home_with_the_role_it_was_given() {
    let dir = scratch("remote");
    let bin = agent(&dir, "");
    let home = dir.join("home");
    let other = dir.join("desk");
    let notes = dir.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    let (_home, _) = coordinator(&home, &bin, &["--remote-listen", "127.0.0.1:0"]);

    let key = run(&["remote-key"], &other, &[]);
    let allow = |role: &str| {
        let said = run(&["allow-desktop"], &home, &[&key, "--role", role]);
        let said: serde_json::Value = serde_json::from_str(&said).unwrap();
        said["link"].as_str().unwrap().to_owned()
    };
    let link = allow("worker");
    run(&["remote-join"], &other, &[&link]);
    let (mut proxy, listening) = desk(&other);
    assert!(listening.is_some());

    let mut client = Client::connect(&other);
    let mut watcher = Client::connect(&other);
    watcher.send(&LocalRequest::Watch);
    watcher.view();
    let add = LocalRequest::AddProject {
        folder: notes.to_string_lossy().into_owned(),
        goal: "Keep notes".into(),
    };
    assert_eq!(client.call(&add), LocalReply::Done);
    let added = client.until(|view| view.mates.len() == 2);
    let mut direct = Client::connect(&home).view_after(&LocalRequest::View);
    direct.cloud = None;
    assert_eq!(added, direct);
    while watcher.view() != added {}

    allow("phone");
    let refused = client.call(&add);
    assert!(matches!(refused, LocalReply::Refused { .. }), "{refused:?}");
    client.view_after(&LocalRequest::View);

    allow("worker");
    let tools = client.call(&LocalRequest::ForgetDesktop {
        fingerprint: key.clone(),
    });
    assert!(matches!(tools, LocalReply::Refused { .. }), "{tools:?}");

    assert_eq!(client.call(&LocalRequest::Shutdown), LocalReply::Done);
    assert!(proxy.0.wait().unwrap().success());
    Client::connect(&home).view_after(&LocalRequest::View);

    run(&["forget-desktop"], &home, &[&key]);
    let (mut proxy, listening) = desk(&other);
    assert_eq!(listening, None);
    assert!(!proxy.0.wait().unwrap().success());
}

#[test]
fn only_the_current_desktop_request_can_be_granted() {
    let dir = scratch("grant");
    let bin = agent(&dir, "");
    let home = dir.join("home");
    let other = dir.join("desk");
    let (_home, _) = coordinator(&home, &bin, &["--remote-listen", "127.0.0.1:0"]);
    let key = run(&["remote-key"], &other, &[]);
    let mut client = Client::connect(&home);
    let ask = |role| LocalRequest::RequestDesktop {
        fingerprint: key.clone(),
        role,
    };
    let LocalReply::Output(output) = client.call(&ask(orbist_protocol::Role::Worker)) else {
        panic!("missing home link")
    };
    run(
        &["remote-join"],
        &other,
        &[output["link"].as_str().unwrap()],
    );
    let pending = |client: &mut Client| {
        let LocalReply::Records { records } = client.call(&LocalRequest::Records {
            scope: "engine".into(),
        }) else {
            panic!("no records")
        };
        records
            .into_iter()
            .find_map(|record| {
                serde_json::from_value::<orbist_protocol::DesktopRequest>(record["value"].clone())
                    .ok()
            })
            .unwrap()
    };
    let previous = pending(&mut client);
    client.call(&ask(orbist_protocol::Role::Phone));
    let current = pending(&mut client);
    assert_eq!(current.role, orbist_protocol::Role::Phone);
    assert!(matches!(
        client.call(&LocalRequest::DecideDesktop {
            request: previous,
            allow: true
        }),
        LocalReply::Refused { .. }
    ));
    assert_eq!(
        client.call(&LocalRequest::DecideDesktop {
            request: current.clone(),
            allow: false
        }),
        LocalReply::Done
    );
    assert!(matches!(
        client.call(&LocalRequest::DecideDesktop {
            request: current,
            allow: true
        }),
        LocalReply::Refused { .. }
    ));
    let (_proxy, listening) = desk(&other);
    assert!(listening.is_none());
}

#[test]
fn remote_without_a_saved_home_link_names_the_missing_file_and_the_fix() {
    let state = tempfile::tempdir().unwrap();
    let output = Command::new(HEADLESS)
        .args(["remote", "--state"])
        .arg(state.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    let missing = state.path().join("remote.json");
    assert!(said.contains(&missing.display().to_string()), "{said}");
    assert!(said.contains("remote-join"), "{said}");
    assert!(said.contains("--state"), "{said}");
    assert!(!said.contains("os error"), "{said}");
}
