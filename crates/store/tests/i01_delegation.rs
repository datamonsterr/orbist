#![allow(clippy::unwrap_used)]

mod support;

use std::sync::atomic::Ordering;

use orbist_domain::projects::NavigationTarget;
use orbist_engine::{execution::Scrubber, work};
use orbist_protocol::{Capture, Command, RequestId};
use orbist_store::{Scope, Store};
use secrecy::SecretString;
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

const CANARY: &str = "sk-canary-retention-77";

fn request(id: &str, text: &str) -> Command {
    Command::Ask {
        request: RequestId(id.into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed(text.into()),
    }
}

#[test]
fn retain_task_export() {
    let path = scratch("retain");
    let (mut home, _) = boot(&path);
    let asks = [
        ("r1", format!("pinned uses {CANARY}")),
        ("r2", "expired".to_owned()),
        ("r3", "unresolved".to_owned()),
        ("r4", "blocked".to_owned()),
        ("r5", "recent".to_owned()),
    ];
    let tasks: Vec<_> = asks
        .iter()
        .map(|(id, text)| {
            let receipt = work::submit(&mut home, "view", &request(id, text)).unwrap();
            receipt.unwrap().task
        })
        .collect();
    work::pin_task(&mut home, &tasks[0]).unwrap();
    work::block(&mut home, &tasks[3].0, "which").unwrap();
    for (task, closed_at) in [(0, 1), (1, 1), (3, 1), (4, 20)] {
        work::close_task(&mut home, &tasks[task], closed_at).unwrap();
    }

    assert_eq!(
        work::retain_tasks(&mut home, 10).unwrap(),
        std::slice::from_ref(&tasks[1])
    );
    assert_eq!(work::retain_tasks(&mut home, 10).unwrap(), []);
    drop(home);

    let source = Store::open(&path.join("orbist.redb")).unwrap();
    let secrets = [SecretString::from(CANARY.to_owned())];
    let scrubber = Scrubber::new(secrets).unwrap();
    let exported = work::history_export(source.export(&[Scope::Engine]).unwrap(), &scrubber);
    let wire = serde_json::to_string(&exported).unwrap();
    assert!(!wire.contains(CANARY));
    assert!(!wire.contains("expired"));

    let restored = scratch("retain-restored");
    Store::open(&restored.join("orbist.redb"))
        .unwrap()
        .import(exported)
        .unwrap();
    let (reopened, _) = boot(&restored);
    let history: Vec<_> = work::history(&reopened, NavigationTarget::Global)
        .unwrap()
        .into_iter()
        .map(|turn| turn.text)
        .collect();
    assert_eq!(
        history,
        ["pinned uses [masked]", "unresolved", "blocked", "recent"]
    );
    assert_eq!(
        work::tasks(&reopened, NavigationTarget::Global)
            .unwrap()
            .len(),
        4
    );
}
