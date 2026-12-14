#![allow(clippy::unwrap_used, clippy::panic)]

use orbist_engine::{Provider, reconstruct};
use orbist_fleet::TurnEvidence;

fn evidence() -> TurnEvidence {
    TurnEvidence {
        attempt: orbist_engine::AttemptId("1".into()),
        objective: "fix the parser".into(),
        acceptance: vec!["tests pass".into()],
        completed: vec!["reproduced".into()],
        tool_results: vec!["cargo test: 1 failed".into()],
        provider_session: Some("first/session-7".into()),
        artifacts: vec!["artifact://log".into(), "artifact://gone".into()],
    }
}

#[test]
fn reconstruct_provider_context() {
    let other = Provider {
        name: "second".into(),
        supports_resume: true,
        may_reconstruct: true,
    };
    let context = reconstruct(&evidence(), &other, &["artifact://log".into()]).unwrap();
    assert!(!context.exact_resume);
    assert!(context.facts.contains(&"reproduced".to_owned()));
    assert!(context.facts.contains(&"artifact://log".to_owned()));
    assert!(!context.facts.contains(&"artifact://gone".to_owned()));
    assert_eq!(context.gaps, ["artifact://gone", "provider session"]);

    let refused = Provider {
        may_reconstruct: false,
        ..other.clone()
    };
    assert!(reconstruct(&evidence(), &refused, &[]).is_none());

    let same = Provider {
        name: "first".into(),
        ..other.clone()
    };
    assert!(reconstruct(&evidence(), &same, &[]).unwrap().exact_resume);
    let without_resume = Provider {
        supports_resume: false,
        ..same
    };
    assert!(
        !reconstruct(&evidence(), &without_resume, &[])
            .unwrap()
            .exact_resume
    );
}
