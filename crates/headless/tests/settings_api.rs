#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use orbist_protocol::{LocalReply, LocalRequest, SettingsChange};
use serde_json::{Value, json};
use support::{Client, agent, coordinator, scratch};

fn records(client: &mut Client, scope: &str) -> (String, Vec<Value>) {
    let asked = LocalRequest::Records {
        scope: scope.into(),
    };
    match client.call(&asked) {
        LocalReply::Records { revision, records } => (revision, records),
        other => panic!("{other:?}"),
    }
}

fn rule(what: &str) -> SettingsChange {
    SettingsChange::SaveRule {
        rule: json!({
            "id": 0, "name": "nightly", "when": "Daily at 2", "what": what,
            "only_if": "", "approved": null, "project": null, "minutes": 5, "zone": "UTC"
        }),
    }
}

#[test]
fn a_settings_change_applies_only_on_the_revision_it_read() {
    let dir = scratch("settings-api");
    let bin = agent(&dir, "exit 0");
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let (read, before) = records(&mut client, "engine");

    let apply = |revision: &str, change| LocalRequest::Apply {
        revision: revision.into(),
        change,
    };
    assert_eq!(client.call(&apply(&read, rule("sweep"))), LocalReply::Done);
    let (now, after) = records(&mut client, "engine");
    assert_ne!(now, read);
    assert_eq!(after.len(), before.len() + 1);

    let outdated = client.call(&apply(&read, rule("again")));
    assert!(
        matches!(outdated, LocalReply::Refused { .. }),
        "{outdated:?}"
    );
    assert_eq!(records(&mut client, "engine").1, after);
}

#[test]
fn a_settings_change_cannot_name_a_record_or_a_scope() {
    let dir = scratch("settings-raw");
    let bin = agent(&dir, "exit 0");
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let (revision, _) = records(&mut client, "engine");
    for scope in ["credentials", "approvals", "effects"] {
        let held = records(&mut client, scope).1;
        let raw = serde_json::to_vec(&json!({"type": "apply", "body": {
            "revision": revision,
            "change": {"type": "put", "body": {"scope": scope, "key": "k", "value": 1}}
        }}))
        .unwrap();
        let mut hostile = Client::connect(&state);
        hostile.send_raw(&raw);
        assert!(hostile.closed());
        assert_eq!(records(&mut client, scope).1, held);
    }
}
