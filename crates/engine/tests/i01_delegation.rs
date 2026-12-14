#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use orbist_domain::{
    projects::NavigationTarget,
    tasks::{AttemptId, AttemptRef, TaskId},
};
use orbist_engine::{
    execution,
    work::{self, SubmitError, Unusable},
};
use orbist_protocol::{Capture, Command, Order, RequestId};
use support::{home, scratch};

const TARGET: NavigationTarget = NavigationTarget::Global;

fn ask(capture: Capture) -> Command {
    Command::Ask {
        request: RequestId("r1".into()),
        target: TARGET,
        capture,
    }
}

#[test]
fn reject_empty_capture() {
    let path = scratch("capture");
    let mut coordinator = home(&path);
    let save = Command::SaveDraft {
        target: TARGET,
        text: "half written".into(),
    };
    work::submit(&mut coordinator, "view", &save).unwrap();
    for (capture, reason) in [
        (Capture::Typed(" \n".into()), Unusable::Empty),
        (Capture::Spoken(String::new()), Unusable::Empty),
        (Capture::Silence, Unusable::Silence),
        (
            Capture::FailedTranscription {
                partial: String::new(),
            },
            Unusable::Transcription,
        ),
    ] {
        assert!(matches!(
            work::submit(&mut coordinator, "view", &ask(capture)),
            Err(SubmitError::Unusable(found)) if found == reason
        ));
        assert_eq!(
            work::draft(&coordinator, TARGET).unwrap().as_deref(),
            Some("half written")
        );
    }
    let partial = Capture::FailedTranscription {
        partial: "fix the".into(),
    };
    work::submit(&mut coordinator, "view", &ask(partial)).unwrap_err();
    drop(coordinator);

    let mut coordinator = home(&path);
    assert_eq!(
        work::draft(&coordinator, TARGET).unwrap().as_deref(),
        Some("fix the")
    );
    assert_eq!(work::tasks(&coordinator, TARGET).unwrap(), []);
    work::submit(
        &mut coordinator,
        "view",
        &ask(Capture::Typed("fix it".into())),
    )
    .unwrap();
    assert_eq!(work::draft(&coordinator, TARGET).unwrap(), None);
    assert_eq!(coordinator.assignments().count(), 0);
}

#[test]
fn execution_stays_closed() {
    let order = Order {
        effect: "push-1".into(),
        attempt: AttemptRef {
            task_id: TaskId("t".into()),
            attempt_id: AttemptId("1".into()),
        },
        generation: 1,
    };
    assert_eq!(execution::dispatch(&order), Err(execution::Closed));
}
