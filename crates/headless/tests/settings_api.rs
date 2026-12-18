#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use orbist_protocol::{LocalReply, LocalRequest, ProjectEdit};
use serde_json::{Value, json};
use support::{Client, agent, coordinator, scratch};

fn records(client: &mut Client, scope: &str) -> Vec<Value> {
    let asked = LocalRequest::Records {
        scope: scope.into(),
    };
    match client.call(&asked) {
        LocalReply::Records { records } => records,
        other => panic!("{other:?}"),
    }
}

#[test]
fn typed_settings_requests_from_two_clients_both_hold() {
    let dir = scratch("settings-api");
    let bin = agent(&dir, "exit 0");
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let notes = dir.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    let mut client = Client::connect(&state);
    let added = client.call(&LocalRequest::AddProject {
        folder: notes.to_string_lossy().into_owned(),
        goal: "Keep notes".into(),
    });
    assert_eq!(added, LocalReply::Done);

    let edit = |edit| LocalRequest::EditProject { project: 1, edit };
    let mut other = Client::connect(&state);
    let named = client.call(&edit(ProjectEdit::Name("Field notes".into())));
    assert_eq!(named, LocalReply::Done);
    assert_eq!(
        client.call(&edit(ProjectEdit::Appearance([2, 4]))),
        LocalReply::Done
    );
    assert_ne!(
        client.call(&edit(ProjectEdit::Appearance([6, 4]))),
        LocalReply::Done
    );
    let tagged = other.call(&edit(ProjectEdit::Tag("field".into())));
    assert_eq!(tagged, LocalReply::Done);
    let held = serde_json::to_string(&records(&mut client, "engine")).unwrap();
    assert!(held.contains("Field notes"), "{held}");
    assert!(held.contains(r#""appearance":[2,4]"#), "{held}");
    assert!(held.contains("\"field\""), "{held}");
}

#[test]
fn no_request_writes_a_named_record() {
    let dir = scratch("settings-raw");
    let bin = agent(&dir, "exit 0");
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    for scope in ["credentials", "approvals", "effects"] {
        let held = records(&mut client, scope);
        let raw = serde_json::to_vec(&json!({"type": "apply", "body": {
            "revision": "",
            "change": {"type": "put", "body": {"scope": scope, "key": "k", "value": 1}}
        }}))
        .unwrap();
        let mut hostile = Client::connect(&state);
        hostile.send_raw(&raw);
        assert!(hostile.closed());
        assert_eq!(records(&mut client, scope), held);
    }
}

#[test]
fn a_keyed_request_applies_once_however_often_it_is_sent() {
    let dir = scratch("settings-keyed");
    let bin = agent(&dir, "exit 0");
    let state = dir.join("home");
    let notes = dir.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    let add = LocalRequest::Keyed {
        key: "first".into(),
        request: Box::new(LocalRequest::AddProject {
            folder: notes.to_string_lossy().into_owned(),
            goal: "Keep notes".into(),
        }),
    };
    let projects = |client: &mut Client| {
        let mut held = records(client, "engine");
        held.retain(|record| record["key"] != "recovery/starts");
        held
    };
    let held = {
        let (_home, _) = coordinator(&state, &bin, &[]);
        let mut client = Client::connect(&state);
        assert_eq!(client.call(&add), LocalReply::Done);
        projects(&mut client)
    };
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    assert_eq!(client.call(&add), LocalReply::Done);
    assert_eq!(projects(&mut client), held);
}

#[test]
fn export_retain_and_reset_require_explicit_scope_and_confirmation() {
    let dir = scratch("settings-data-ops");
    let bin = agent(&dir, "exit 0");
    let state = dir.join("home");
    let notes = dir.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    assert_eq!(
        client.call(&LocalRequest::AddProject {
            folder: notes.to_string_lossy().into_owned(),
            goal: "Keep notes".into(),
        }),
        LocalReply::Done
    );

    let LocalReply::Output(exported) = client.call(&LocalRequest::ExportData {
        scopes: vec!["engine".into()],
    }) else {
        panic!("expected export output");
    };
    assert_eq!(exported["schema"], orbist_store::CURRENT_SCHEMA);
    let exported_rows = exported["records"].as_array().unwrap();
    assert_ne!(exported_rows.as_slice(), [] as [Value; 0]);
    assert!(exported_rows.iter().all(|row| row["scope"] == "engine"));

    let before = records(&mut client, "engine");
    assert_ne!(before, [] as [Value; 0]);

    let LocalReply::Output(preview) = client.call(&LocalRequest::PreviewRetain {
        scope: "engine".into(),
        older_than: u64::MAX,
    }) else {
        panic!("expected retain preview");
    };
    let expected_count = preview["count"].as_u64().unwrap();
    assert!(expected_count >= before.len() as u64);

    assert!(matches!(
        client.call(&LocalRequest::ConfirmRetain {
            scope: "engine".into(),
            older_than: u64::MAX,
            confirm_scope: "attempts".into(),
            confirm_older_than: u64::MAX,
        }),
        LocalReply::Refused { .. }
    ));
    assert_eq!(records(&mut client, "engine"), before);

    assert!(matches!(
        client.call(&LocalRequest::ResetData {
            scopes: vec!["engine".into()],
            confirm_scopes: vec!["attempts".into()],
        }),
        LocalReply::Refused { .. }
    ));
    assert_eq!(records(&mut client, "engine"), before);

    assert_eq!(
        client.call(&LocalRequest::ResetData {
            scopes: vec!["engine".into()],
            confirm_scopes: vec!["engine".into()],
        }),
        LocalReply::Done
    );
    assert_eq!(records(&mut client, "engine"), [] as [Value; 0]);
}

#[test]
#[allow(clippy::too_many_lines)]
fn heavy_allowlist_hooks_service_report_and_scoped_process_check() {
    use orbist_engine::desktop::HostProcesses;
    use orbist_fleet::{Identity, Job, Processes, register_job};
    use orbist_store::Store;
    use std::process::Command;

    let dir = scratch("settings-heavy-jobs");
    let bin = agent(&dir, "exit 0");
    let state = dir.join("home");
    std::fs::create_dir_all(&state).unwrap();

    let mut target_child = Command::new("sleep").arg("60").spawn().unwrap();
    let mut reused_child = Command::new("sleep").arg("60").spawn().unwrap();
    let mut other_child = Command::new("sleep").arg("60").spawn().unwrap();

    let target_pid = target_child.id();
    let reused_pid = reused_child.id();
    let other_pid = other_child.id();

    let processes = HostProcesses;
    let target_identity = processes.identity(target_pid).unwrap();
    let other_identity = processes.identity(other_pid).unwrap();
    let stale_identity = Identity {
        started: target_identity.started.wrapping_add(9999),
        command: "unrelated-job".to_owned(),
    };

    {
        let mut store = Store::open(&state.join("orbist.redb")).unwrap();
        register_job(
            &mut store,
            &Job {
                pid: target_pid,
                identity: target_identity,
                scope: "scope-a".to_owned(),
            },
        )
        .unwrap();
        register_job(
            &mut store,
            &Job {
                pid: reused_pid,
                identity: stale_identity,
                scope: "scope-a".to_owned(),
            },
        )
        .unwrap();
        register_job(
            &mut store,
            &Job {
                pid: other_pid,
                identity: other_identity,
                scope: "scope-b".to_owned(),
            },
        )
        .unwrap();
    }

    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);

    assert!(matches!(
        client.call(&LocalRequest::RunHeavy {
            task: "heavy".into(),
            command: "echo hi".into(),
            effect: Some("e0".into()),
        }),
        LocalReply::Refused { .. }
    ));

    assert_eq!(
        client.call(&LocalRequest::SetHeavyConfig {
            allowlist: vec!["echo hi".into()],
            pre_hook: Some("echo vetoed && exit 1".into()),
            post_hook: None,
        }),
        LocalReply::Done
    );
    let LocalReply::Output(vetoed) = client.call(&LocalRequest::RunHeavy {
        task: "heavy".into(),
        command: "echo hi".into(),
        effect: Some("e1".into()),
    }) else {
        panic!("expected vetoed heavy output");
    };
    assert!(vetoed["ran"].is_null());
    assert_eq!(vetoed["hook_failure"], "vetoed");
    assert!(vetoed["load"].is_object());

    assert_eq!(
        client.call(&LocalRequest::SetHeavyConfig {
            allowlist: vec!["echo hi".into()],
            pre_hook: None,
            post_hook: Some("echo post-note && exit 1".into()),
        }),
        LocalReply::Done
    );
    assert!(matches!(
        client.call(&LocalRequest::RunHeavy {
            task: "heavy".into(),
            command: "echo hi; id".into(),
            effect: Some("e2".into()),
        }),
        LocalReply::Refused { .. }
    ));
    let LocalReply::Output(ran) = client.call(&LocalRequest::RunHeavy {
        task: "heavy".into(),
        command: "echo hi".into(),
        effect: Some("e3".into()),
    }) else {
        panic!("expected heavy output");
    };
    assert_eq!(ran["ran"]["succeeded"], true);
    assert_eq!(ran["hook_failure"], "post-note");

    let LocalReply::Output(report) = client.call(&LocalRequest::ServiceReport) else {
        panic!("expected service report");
    };
    assert_eq!(report["service"].get("authorized"), Some(&json!(null)));
    assert_eq!(report["config"]["allowlist"], json!(["echo hi"]));
    assert_eq!(report["last"]["hook_failure"], "post-note");
    assert!(matches!(
        client.call(&LocalRequest::RunServiceAction {
            action: "restart_fsevents".into(),
            confirmed: false,
        }),
        LocalReply::Refused { .. }
    ));

    let LocalReply::Output(cleaned) = client.call(&LocalRequest::CheckProcess {
        pid: target_pid,
        scope: "scope-a".into(),
    }) else {
        panic!("expected cleanup output");
    };
    assert_eq!(cleaned["terminated"], json!([target_pid]));
    assert_eq!(cleaned["unresolved"], json!([]));
    let LocalReply::Output(recycled) = client.call(&LocalRequest::CheckProcess {
        scope: "scope-a".into(),
        pid: reused_pid,
    }) else {
        panic!("expected stale process report")
    };
    assert_eq!(recycled["unresolved"], json!([reused_pid]));

    target_child.wait().ok();
    assert!(reused_child.try_wait().unwrap().is_none());
    assert!(other_child.try_wait().unwrap().is_none());
    reused_child.kill().ok();
    reused_child.wait().ok();
    other_child.kill().ok();
    other_child.wait().ok();
}

#[test]
fn copy_retention_removes_only_finished_clean_copies() {
    orbist_trace::skip!("Service restart journey over temporary copies");
    let dir = scratch("copy-retention");
    let bin = agent(&dir, "exit 0");
    let state = dir.join("home");
    let (running, _) = coordinator(&state, &bin, &[]);
    let repository = dir.join("repository");
    std::fs::create_dir_all(&repository).unwrap();
    let git = |args: &[&str], at: &std::path::Path| {
        let status = std::process::Command::new("git")
            .current_dir(at)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    };
    git(&["init", "-q", "-b", "main"], &repository);
    git(
        &["commit", "-q", "--allow-empty", "-m", "base"],
        &repository,
    );
    let copies = state.join("copies");
    std::fs::create_dir_all(&copies).unwrap();
    for task in ["done", "open"] {
        let target = copies.join(task);
        git(
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                target.to_str().unwrap(),
            ],
            &repository,
        );
    }
    let mut client = Client::connect(&state);
    assert_eq!(
        client.call(&LocalRequest::CloseTask {
            task: "done".into(),
            at: 1,
        }),
        LocalReply::Done
    );
    let LocalReply::Output(reply) = client.call(&LocalRequest::SetCopyRetention { days: Some(1) })
    else {
        panic!("expected retention output");
    };
    assert_eq!(reply["removed"], json!(["done"]));
    assert!(!copies.join("done").exists());
    assert!(copies.join("open").exists());
    assert!(state.join("copy-retention.json").exists());
    assert_eq!(
        client.call(&LocalRequest::CloseTask {
            task: "open".into(),
            at: 1
        }),
        LocalReply::Done
    );
    drop(client);
    drop(running);
    let (_restarted, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    assert!(!copies.join("open").exists());
    assert!(matches!(
        client.call(&LocalRequest::SetCopyRetention { days: None }),
        LocalReply::Output(_)
    ));
    assert!(!state.join("copy-retention.json").exists());
}
