#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use orbist_domain::projects::NavigationTarget;
use orbist_engine::desktop::{
    Approval, Ruled, decide_approval, decide_waiting, pending_approvals, queue_run,
    request_approval,
};
use orbist_engine::execution::Ask;
use orbist_engine::work;
use orbist_fleet::Coordinator;
use orbist_protocol::{Capture, Command, RequestId};
use support::{home, scratch};

fn started(home: &mut Coordinator) -> String {
    let command = Command::Ask {
        request: RequestId("request-1".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("publish".into()),
    };
    let task = work::submit(home, "view", &command)
        .unwrap()
        .unwrap()
        .task
        .0;
    queue_run(home, &task).unwrap();
    task
}

fn waiting(home: &mut Coordinator, task: &str, detail: &str) -> Approval {
    let ask = Ask {
        tool: "shell".into(),
        detail: detail.into(),
    };
    match request_approval(home, task, &ask).unwrap() {
        Ruled::Waiting(approval) => *approval,
        other => panic!("expected a pending approval, got {other:?}"),
    }
}

#[test]
fn a_pending_approval_survives_a_restart() {
    let path = scratch("pending-approval");
    let mut first = home(&path);
    let task = started(&mut first);
    let asked = waiting(&mut first, &task, "git push");
    assert_eq!(waiting(&mut first, &task, "git push"), asked);
    drop(first);

    let mut reopened = home(&path);
    assert_eq!(
        pending_approvals(&reopened).unwrap(),
        std::slice::from_ref(&asked)
    );
    assert_eq!(waiting(&mut reopened, &task, "git push"), asked);

    assert!(decide_waiting(&mut reopened, &asked, true).unwrap());
    assert_eq!(pending_approvals(&reopened).unwrap(), []);
    let ask = Ask {
        tool: "shell".into(),
        detail: "git push".into(),
    };
    assert!(matches!(
        request_approval(&mut reopened, &task, &ask).unwrap(),
        Ruled::Allowed
    ));
    assert_ne!(waiting(&mut reopened, &task, "git push").id, asked.id);
}

#[test]
fn a_decision_delivered_to_a_live_agent_is_not_kept() {
    let mut home = home(&scratch("live-approval"));
    let task = started(&mut home);
    let asked = waiting(&mut home, &task, "git push");

    assert!(decide_approval(&mut home, &asked, true).unwrap());

    assert_eq!(pending_approvals(&home).unwrap(), []);
    assert_ne!(waiting(&mut home, &task, "git push").id, asked.id);
}
