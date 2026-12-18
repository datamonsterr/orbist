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
