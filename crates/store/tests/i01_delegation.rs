#![allow(clippy::unwrap_used)]

mod support;

use std::sync::atomic::Ordering;

use orbist_domain::projects::NavigationTarget;
use orbist_engine::work;
use orbist_protocol::{Capture, Command, RequestId};
use support::{DIE_BEFORE_ACKNOWLEDGMENT, DIE_BEFORE_COMMIT, boot, scratch};

fn ask(text: &str) -> Command {
    Command::Ask {
        request: RequestId("request-1".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed(text.into()),
    }
}

#[test]
fn recover_ask_commit() {
    for fault in [DIE_BEFORE_COMMIT, DIE_BEFORE_ACKNOWLEDGMENT] {
        let path = scratch(&format!("ask-{fault}"));
        let (mut home, failing) = boot(&path);
        failing.store(fault, Ordering::SeqCst);
        assert!(work::submit(&mut home, "view", &ask("fix")).is_err());
        drop(home);

        let (mut home, _) = boot(&path);
        let survivors = work::tasks(&home, NavigationTarget::Global).unwrap();
        let turns = work::history(&home, NavigationTarget::Global).unwrap();
        assert_eq!(survivors.len(), usize::from(fault != DIE_BEFORE_COMMIT));
        assert_eq!(turns.len(), survivors.len());

        let receipt = work::submit(&mut home, "view", &ask("fix"))
            .unwrap()
            .unwrap();
        let tasks = work::tasks(&home, NavigationTarget::Global).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, receipt.task);
        assert_eq!(tasks[0].input, "fix");
        assert_eq!(
            work::history(&home, NavigationTarget::Global)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            work::submit(&mut home, "view", &ask("fix")).unwrap(),
            Some(receipt)
        );
        assert!(matches!(
            work::submit(&mut home, "view", &ask("another")),
            Err(work::SubmitError::Reused)
        ));
        assert_eq!(
            work::tasks(&home, NavigationTarget::Global).unwrap().len(),
            1
        );
    }
}
