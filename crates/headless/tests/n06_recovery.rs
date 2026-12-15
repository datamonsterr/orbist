#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use orbist_domain::projects::NavigationTarget;
use orbist_protocol::{Capture, Command, CrewStatus, LocalReply, LocalRequest, RequestId, RunView};
use support::{Client, agent, coordinator};

const WAIT: &str = r#"
read line
echo '{"type":"system","subtype":"init","session_id":"original"}'
echo '{"type":"control_request","request_id":"a","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo hello"}}}'
read reply
"#;

fn restart(session: &str) {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path();
    let state = dir.join("home");
    let bin = agent(dir, WAIT);
    let (home, _) = coordinator(&state, &bin, &[]);
    let mut watcher = Client::connect(&state);
    watcher.send(&LocalRequest::Watch);
    let mut client = Client::connect(&state);
    let accepted = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId("checkpoint".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("write notes".into()),
    }));
    assert!(matches!(accepted, LocalReply::Accepted { .. }));
    let run = loop {
        let view = watcher.view();
        if !view.approvals.is_empty()
            && view.runs[0]
                .recovery
                .as_ref()
                .is_some_and(|copy| copy.confirmed_at.is_some())
        {
            break view.runs[0].clone();
        }
    };
    let copy = run.recovery.as_ref().unwrap();
    assert_eq!(copy.restored_from, None);
    assert_eq!(
        client.view_after(&LocalRequest::View).runs[0].recovery,
        run.recovery
    );
    let mut legacy = serde_json::to_value(&run).unwrap();
    legacy.as_object_mut().unwrap().remove("recovery");
    let older: RunView = serde_json::from_value(legacy.clone()).unwrap();
    assert!(older.recovery.is_none());
    assert_eq!(serde_json::to_value(older).unwrap(), legacy);
    drop((watcher, client, home));

    agent(
        dir,
        &format!(
            r#"
read line
case "$*" in *"--resume original"*) ;; *) exit 1 ;; esac
echo changed > notes
echo '{{"type":"result","session_id":"{session}","result":"done"}}'
"#
        ),
    );
    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let view =
        client.until(|view| matches!(view.runs[0].status, CrewStatus::Landed | CrewStatus::Failed));
    assert_eq!(view.runs[0].status, CrewStatus::Landed);
    let newer = view.runs[0].recovery.as_ref().unwrap();
    assert!(newer.confirmed_at > copy.confirmed_at);
    assert!(newer.lag_ms.is_some());
    assert_eq!(
        newer.restored_from,
        if session == "original" {
            copy.confirmed_at
        } else {
            None
        }
    );
    drop((client, home));

    let (_home, _) = coordinator(&state, &bin, &[]);
    assert_eq!(
        Client::connect(&state).view_after(&LocalRequest::View).runs[0]
            .recovery
            .as_ref(),
        Some(newer)
    );
}

#[test]
fn watch_and_restart_preserve_the_source_after_a_new_capture() {
    restart("original");
}

#[test]
fn a_replacement_session_does_not_claim_a_restore() {
    restart("replacement");
}
