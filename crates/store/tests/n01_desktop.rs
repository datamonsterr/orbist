#![allow(clippy::unwrap_used)]

mod support;

use std::sync::atomic::Ordering;

use orbist_domain::projects::NavigationTarget;
use orbist_engine::work;
use orbist_protocol::{Capture, Command, RequestId};
use support::{DIE_BEFORE_ACKNOWLEDGMENT, DIE_BEFORE_COMMIT, boot, scratch};

fn draft(text: &str) -> Command {
    Command::SaveDraft {
        target: NavigationTarget::Global,
        text: text.into(),
    }
}

fn send(text: &str) -> Command {
    Command::Ask {
        request: RequestId("request-1".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed(text.into()),
    }
}

#[test]
fn recover_draft_dispatch() {
    let path = scratch("draft");
    let (mut home, failing) = boot(&path);
    work::submit(&mut home, "view", &draft("first")).unwrap();
    failing.store(DIE_BEFORE_COMMIT, Ordering::SeqCst);
    assert!(work::submit(&mut home, "view", &draft("second")).is_err());
    drop(home);

    let (mut home, failing) = boot(&path);
    assert_eq!(
        work::draft(&home, NavigationTarget::Global).unwrap(),
        Some("first".to_owned())
    );
    failing.store(DIE_BEFORE_ACKNOWLEDGMENT, Ordering::SeqCst);
    assert!(work::submit(&mut home, "view", &send("first")).is_err());
    drop(home);

    let (mut home, _) = boot(&path);
    assert_eq!(work::draft(&home, NavigationTarget::Global).unwrap(), None);
    work::submit(&mut home, "view", &send("first")).unwrap();
    assert_eq!(
        work::tasks(&home, NavigationTarget::Global).unwrap().len(),
        1
    );
}
