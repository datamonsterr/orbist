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

#[cfg(unix)]
mod recovery {
    use super::*;
    use orbist_engine::{
        desktop::{self, Journal, RunState, Setup},
        execution::{self, Programs},
    };
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    fn start(data: &Path, programs: &Programs) -> (Coordinator, String) {
        let driver = data.join("claude");
        fs::write(&driver, "#!/bin/sh\necho 2.1.121\n").unwrap();
        fs::set_permissions(driver, fs::Permissions::from_mode(0o755)).unwrap();
        let mut coord = home(data);
        let task = started(&mut coord);
        let setup = Setup { data, programs };
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        (coord, task)
    }

    fn reopen(setup: Setup<'_>) -> Coordinator {
        let mut coord = home(setup.data);
        desktop::recover_runs(&mut coord, setup).unwrap();
        coord
    }

    #[test]
    fn crash_loop_requires_review_after_three_recoveries() {
        let data = scratch("crash-loop");
        let programs = Programs::confined(&data, &data);
        let setup = Setup {
            data: &data,
            programs: &programs,
        };
        let (coord, task) = start(&data, &programs);
        drop(coord);
        for count in 1..=3 {
            let mut coord = reopen(setup);
            let known = execution::attempts(&Journal(&mut coord)).unwrap();
            assert_eq!(known[0].consecutive_recoveries, count);
            drop(coord);
            // A crash after queuing, before launch, cannot spend another recovery.
            let mut coord = reopen(setup);
            assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        }
        for _ in 0..2 {
            let mut coord = reopen(setup);
            assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
            let run = desktop::runs(&coord).unwrap().remove(0);
            assert_eq!(run.state, RunState::Failed);
            assert!(run.detail.contains("retry"));
        }
        let mut coord = reopen(setup);
        queue_run(&mut coord, &task).unwrap();
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        drop(coord);
        let mut coord = reopen(setup);
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        desktop::settle_run(
            &mut coord,
            setup,
            &task,
            Ok(execution::Turn {
                session: "restored".into(),
                reply: "done".into(),
                tokens: 0,
            }),
        )
        .unwrap();
        let known = execution::attempts(&Journal(&mut coord)).unwrap();
        assert_eq!(known[0].consecutive_recoveries, 0);
        drop(coord);
        assert_eq!(
            desktop::runs(&reopen(setup)).unwrap()[0].state,
            RunState::Done
        );
    }

    #[test]
    fn pending_question_holds_until_answer_and_finished_attempt_never_resumes() {
        let data = scratch("crash-question");
        let programs = Programs::confined(&data, &data);
        let setup = Setup {
            data: &data,
            programs: &programs,
        };
        let (mut coord, task) = start(&data, &programs);
        work::block(&mut coord, &task, "which branch?").unwrap();
        drop(coord);
        let mut coord = reopen(setup);
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        desktop::answer(&mut coord, &task, "which branch?", "main").unwrap();
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        execution::finish_attempt(&mut Journal(&mut coord), &task).unwrap();
        drop(coord);
        let mut coord = reopen(setup);
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
    }

    #[test]
    fn interrupted_approval_waits_for_an_answer_and_stop_survives_a_crash() {
        let data = scratch("crash-approval");
        let programs = Programs::confined(&data, &data);
        let setup = Setup {
            data: &data,
            programs: &programs,
        };
        let (mut coord, task) = start(&data, &programs);
        let asked = waiting(&mut coord, &task, "git push");
        drop(coord);
        let mut coord = reopen(setup);
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        assert_eq!(
            desktop::runs(&coord).unwrap()[0].state,
            RunState::WaitingOnUser
        );
        assert!(decide_waiting(&mut coord, &asked, true).unwrap());
        assert_eq!(desktop::prepare_runs(&mut coord, setup).unwrap().len(), 1);
        execution::request_stop(&mut Journal(&mut coord), &task).unwrap();
        drop(coord);
        let mut coord = reopen(setup);
        assert!(desktop::prepare_runs(&mut coord, setup).unwrap().is_empty());
        assert_eq!(desktop::runs(&coord).unwrap()[0].detail, "Stopped");
    }
}
