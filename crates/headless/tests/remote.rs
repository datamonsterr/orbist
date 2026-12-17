#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic, clippy::too_many_lines)]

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

#[test]
fn mutating_workspace_repo_knowledge_and_context_requests_are_refused_for_remote_callers() {
    let dir = scratch("remote-refuse-context");
    let bin = agent(&dir, "");
    let home = dir.join("home");
    let other = dir.join("desk");
    let notes = dir.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    let (_home, _) = coordinator(&home, &bin, &["--remote-listen", "127.0.0.1:0"]);

    let key = run(&["remote-key"], &other, &[]);
    let said = run(&["allow-desktop"], &home, &[&key, "--role", "worker"]);
    let said: serde_json::Value = serde_json::from_str(&said).unwrap();
    let link = said["link"].as_str().unwrap();
    run(&["remote-join"], &other, &[link]);
    let (mut proxy, listening) = desk(&other);
    assert!(listening.is_some());

    let mut owner = Client::connect(&home);
    assert_eq!(
        owner.call(&LocalRequest::AddProject {
            folder: notes.to_string_lossy().into_owned(),
            goal: "Keep private instructions local".into(),
        }),
        LocalReply::Done
    );
    assert_eq!(
        owner.call(&LocalRequest::SaveInstructions {
            project: 1,
            shared: "shared check rule".into(),
            private: "secret local only rule".into(),
        }),
        LocalReply::Done
    );

    let mut remote = Client::connect(&other);
    let peer_view = remote.until(|view| view.mates.len() >= 2);
    assert!(
        peer_view
            .mates
            .iter()
            .all(|mate| mate.private_instructions.is_empty()),
        "private instructions must be stripped from remote views"
    );

    let disallowed = [
        LocalRequest::CreateWorkspace {
            name: "other".into(),
        },
        LocalRequest::SwitchWorkspace {
            workspace: "other".into(),
        },
        LocalRequest::AddRepository {
            project: 1,
            folder: notes.to_string_lossy().into_owned(),
        },
        LocalRequest::RemoveRepository {
            project: 1,
            repository: 0,
        },
        LocalRequest::MoveRepository {
            project: 1,
            repository: 0,
            destination: notes.to_string_lossy().into_owned(),
        },
        LocalRequest::SelectRepository {
            project: 1,
            repository: 0,
        },
        LocalRequest::RunGit {
            target: orbist_domain::projects::GitTarget {
                project: orbist_domain::projects::ProjectId(1),
                repository: 0,
                revision: 1,
            },
            arguments: vec!["status".into()],
        },
        LocalRequest::SaveKnowledge {
            id: "k1".into(),
            collection: "col".into(),
            kind: orbist_protocol::KnowledgeKind::Finding,
            text: "finding".into(),
            source: "notes.md".into(),
        },
        LocalRequest::RemoveKnowledge { id: "k1".into() },
        LocalRequest::EnableKnowledgeCollection {
            collection: "col".into(),
            enabled: false,
        },
        LocalRequest::NoteKnowledgeUsed {
            task: "t1".into(),
            entry: "k1".into(),
        },
        LocalRequest::ShareArtifact {
            task: "t1".into(),
            name: "out.log".into(),
        },
        LocalRequest::OpenArtifact {
            task: "t1".into(),
            name: "out.log".into(),
        },
        LocalRequest::SetSpecLocation {
            project: 1,
            path: "spec/product.md".into(),
        },
        LocalRequest::PublishSpec {
            project: 1,
            update: "u1".into(),
            base: "b1".into(),
            content: "c1".into(),
        },
        LocalRequest::SaveInstructions {
            project: 1,
            shared: "s".into(),
            private: "p".into(),
        },
        LocalRequest::CheckDrift {
            project: 1,
            spec: "s".into(),
            documentation: "d".into(),
            code: "c".into(),
            tests: "t".into(),
            settings: vec![],
        },
        LocalRequest::NoteCorrection {
            project: 1,
            correction: "use sentence case".into(),
            evidence: "ev".into(),
        },
        LocalRequest::NoteFailure {
            project: 1,
            failure: "broken test".into(),
            evidence: "cargo test".into(),
            reproducible: true,
        },
        LocalRequest::ApproveSuggestion {
            project: 1,
            kind: "preference".into(),
            subject: "use sentence case".into(),
            wording: None,
            personal: false,
            receipt: "r1".into(),
        },
        LocalRequest::DismissSuggestion {
            project: 1,
            kind: "preference".into(),
            subject: "use sentence case".into(),
        },
        LocalRequest::UndoPreference {
            receipt: "r1".into(),
        },
        LocalRequest::PromotePreference {
            receipt: "r1".into(),
        },
        LocalRequest::RecordEvidence {
            task: "t1".into(),
            criterion: Some("c1".into()),
            check: Some("ok".into()),
            finish: false,
        },
    ];

    for request in disallowed {
        let reply = remote.call(&request);
        assert!(
            matches!(reply, LocalReply::Refused { .. }),
            "expected remote refusal for {request:?}, got {reply:?}"
        );
    }

    assert_eq!(remote.call(&LocalRequest::Shutdown), LocalReply::Done);
    assert!(proxy.0.wait().unwrap().success());
}
