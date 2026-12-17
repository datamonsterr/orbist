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

    let (home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let view = client.view_after(&LocalRequest::View);
    assert_eq!(view.approvals, std::slice::from_ref(&asked));
    thread::sleep(Duration::from_millis(500));
    assert_eq!(client.view_after(&LocalRequest::View).approvals.len(), 1);

    let approve = LocalRequest::Approve {
        lifetime: orbist_protocol::local::ApprovalLifetime::Once,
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
    drop((client, watcher, home));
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

fn repeated_ask(text: &str) -> LocalRequest {
    LocalRequest::Submit(Command::Ask {
        request: RequestId("lost-reply".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed(text.into()),
    })
}

#[test]
fn replay_ask_after_lost_reply_and_restart() {
    let dir = scratch("lost");
    let bin = agent(&dir, ASKS);
    let state = dir.join("home");
    let ask = repeated_ask("prepare a release");
    let task = {
        let (_home, _) = coordinator(&state, &bin, &[]);
        let mut writer = Client::connect(&state);
        writer.send(&ask);
        let observed = Client::connect(&state).until(|v| !v.approvals.is_empty());
        observed.approvals[0].task.clone()
    };
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut retry = Client::connect(&state);
    assert_eq!(
        retry.call(&ask),
        LocalReply::Accepted { task: task.clone() }
    );
    assert!(matches!(
        retry.call(&repeated_ask("different input")),
        LocalReply::Refused { .. }
    ));
    let view = retry.view_after(&LocalRequest::View);
    assert_eq!(view.mates[0].history, ["prepare a release"]);
    assert_eq!(view.runs.len(), 1);
    assert_eq!(view.runs[0].task, task);
}

#[test]
fn opposing_clients_spend_one_approval() {
    let dir = scratch("race");
    let bin = agent(&dir, ASKS);
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut left = Client::connect(&state);
    let mut right = Client::connect(&state);
    assert!(matches!(
        left.call(&repeated_ask("publish")),
        LocalReply::Accepted { .. }
    ));
    let view = right.until(|v| !v.approvals.is_empty());
    let decision = |allow| LocalRequest::Approve {
        lifetime: orbist_protocol::local::ApprovalLifetime::Once,
        approval: view.approvals[0].id.clone(),
        allow,
    };
    left.send(&decision(true));
    right.send(&decision(false));
    let replies = (left.receive(), right.receive());
    assert!(
        matches!(
            replies,
            (LocalReply::Done, LocalReply::Refused { .. })
                | (LocalReply::Refused { .. }, LocalReply::Done)
        ),
        "{replies:?}"
    );
    let finished = left.until(|v| v.runs[0].status == CrewStatus::Landed);
    assert_eq!(
        finished.runs[0].detail,
        if replies.0 == LocalReply::Done {
            "allowed"
        } else {
            "denied"
        }
    );
    assert_eq!(finished.approvals, []);
    assert_eq!(finished.turns.len(), 1);
}

#[test]
fn authorize_worker_during_active_work() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let bin = agent(dir, ASKS);
    let state = dir.join("home");
    let (_home, printed) = coordinator(&state, &bin, &["--offer", "box=worker"]);
    let mut client = Client::connect(&state);
    let LocalReply::Accepted { task } = client.call(&repeated_ask("prepare a release")) else {
        panic!("expected an active task");
    };
    let before = client.until(|v| !v.approvals.is_empty());
    assert_eq!(before.machines, []);
    let token = printed
        .iter()
        .find_map(|line| line.strip_prefix("offer box "))
        .unwrap();
    let installed = agent(&dir.join("target"), ASKS);
    let _worker = worker(&dir.join("box"), &installed, "box", token);
    let enrolled = client.until(|v| {
        v.machines
            .iter()
            .any(|m| m.name == "box" && !m.drivers.is_empty())
    });
    assert_eq!(enrolled.machines[0].drivers, ["claude 9.9"]);
    assert_eq!(enrolled.approvals, before.approvals);
    assert_eq!(
        client.call(&LocalRequest::Approve {
            lifetime: orbist_protocol::local::ApprovalLifetime::Once,
            approval: before.approvals[0].id.clone(),
            allow: true
        }),
        LocalReply::Done
    );
    let finished = client.until(|v| {
        v.runs
            .iter()
            .any(|r| r.task == task && r.status == CrewStatus::Landed)
    });
    assert_eq!(finished.runs[0].detail, "allowed");
}
