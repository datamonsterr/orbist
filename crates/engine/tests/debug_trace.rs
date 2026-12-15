#![allow(clippy::unwrap_used)]

mod support;

use orbist_domain::projects::NavigationTarget;
use orbist_engine::work;
use orbist_protocol::{Capture, Command, RequestId};

#[test]
fn records_accepted_speech_and_steering_once_without_drafts() {
    let mut home = support::home(&support::scratch("trace"));
    let identity = home.identity().clone();
    let mut events = orbist_trace::subscribe();
    let target = NavigationTarget::Global;
    let draft = Command::SaveDraft {
        target,
        text: "private draft".into(),
    };
    work::submit(&mut home, "owner", &draft).unwrap();
    assert!(events.try_recv().is_err());
    let command = Command::Ask {
        request: RequestId("voice".into()),
        target,
        capture: Capture::Spoken("check this".into()),
    };
    let receipt = work::submit(&mut home, "owner", &command).unwrap().unwrap();
    work::submit(&mut home, "owner", &command).unwrap();
    work::steer(&mut home, &identity, &receipt.task, 0, "adjust plan").unwrap();

    let chat = events.try_recv().unwrap();
    assert_eq!(chat["event"], "chat.user");
    assert_eq!(chat["fields"]["kind"], "spoken");
    assert_eq!(chat["fields"]["conversation"], "global");
    assert_eq!(chat["fields"]["task"], receipt.task.0);
    assert_eq!(chat["fields"]["text"], "check this");
    let steer = events.try_recv().unwrap();
    assert_eq!(steer["event"], "steering.sent");
    assert_eq!(steer["fields"]["task"], receipt.task.0);
    assert_eq!(steer["fields"]["text"], "adjust plan");
}
