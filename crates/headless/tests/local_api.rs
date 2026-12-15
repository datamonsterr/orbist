#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{thread, time::Duration};

use orbist_domain::projects::NavigationTarget;
use orbist_domain::tasks::AttemptId;
use orbist_protocol::{
    Capture, CardKind, Command, CrewStatus, LocalReply, LocalRequest, RequestId,
};
use support::{Client, agent, coordinator, scratch, worker};

const ASKS: &str = r#"
read line
echo '{"type":"control_request","request_id":"a","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo publish"}}}'
read reply
case "$reply" in *'"allow"'*) said=allowed ;; *) said=denied ;; esac
printf '{"type":"result","is_error":false,"session_id":"s1","result":"%s","usage":{"input_tokens":3,"output_tokens":4}}\n' "$said"
"#;

#[test]
fn a_service_runs_an_ask_and_keeps_its_approval_across_a_restart() {
    let dir = scratch("local-api");
    let bin = agent(&dir, ASKS);
    let state = dir.join("home");
    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let mut watcher = Client::connect(&state);
    watcher.send(&LocalRequest::Watch);

    let accepted = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId("request-1".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("publish it".into()),
    }));
    let LocalReply::Accepted { task } = accepted else {
        panic!("{accepted:?}");
    };
    let asked = loop {
        let view = watcher.view();
        if let Some(approval) = view.approvals.first() {
            assert_eq!(view.mates[0].crew[0].status, CrewStatus::Asking);
            assert_eq!(view.cards[0].kind, CardKind::Approval);
            break approval.clone();
        }
    };
    assert_eq!(asked.task, task);
    assert_eq!(asked.summary, "Bash: cargo publish");
    drop(home);

    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let view = client.view_after(&LocalRequest::View);
    assert_eq!(view.approvals, std::slice::from_ref(&asked));
    thread::sleep(Duration::from_millis(500));
    assert_eq!(client.view_after(&LocalRequest::View).approvals.len(), 1);

    let approve = LocalRequest::Approve {
        approval: asked.id.clone(),
        allow: true,
    };
    assert_eq!(client.call(&approve), LocalReply::Done);
    let finished = client.until(|view| {
        view.runs
            .iter()
            .any(|run| run.task == task && run.status == CrewStatus::Landed)
    });
    assert_eq!(finished.runs[0].detail, "allowed");
    assert_eq!(finished.turns[0].tokens, 7);
    assert_eq!(finished.approvals, []);
    assert_eq!(finished.mates[0].history, ["publish it"]);
    assert!(finished.logins.iter().any(|login| login.system));
    assert!(matches!(client.call(&approve), LocalReply::Refused { .. }));
    drop((client, watcher, _home));
    let store = orbist_store::Store::open(&state.join("orbist.redb")).unwrap();
    let copy = orbist_fleet::Checkpoint::latest(&store, &AttemptId(task.clone()))
        .unwrap()
        .unwrap();
    assert_eq!(copy.evidence.objective, "publish it");
}

#[test]
fn a_worker_reports_its_installed_agents_to_the_home() {
    let dir = scratch("discovery");
    let bin = agent(&dir, ASKS);
    let state = dir.join("home");
    let (_home, printed) = coordinator(&state, &bin, &["--offer", "box=worker"]);
    let token = printed
        .iter()
        .find_map(|line| line.strip_prefix("offer box "))
        .unwrap();
    let mut client = Client::connect(&state);
    let _worker = worker(&dir.join("box"), &bin, "box", token);

    let view = client.until(|view| !view.machines.is_empty());
    assert_eq!(view.machines[0].name, "box");
    assert_eq!(view.machines[0].drivers, ["claude 9.9"]);
}
