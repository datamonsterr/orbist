#![allow(clippy::unwrap_used)]
mod system1;
use orbist_engine::execution::approve;
use orbist_policy::{Lifetime, Permission, Review};
use orbist_system1::{Failure, Question};
use serde_json::json;
use system1::*;

#[test]
fn contain_output_secrets() {
    let mut r = rig(Permission::Allow);
    r.config.extract = true;
    for text in [
        "cmd canary",
        r#"{"nested":{"token":"canary"}}"#,
        "stderr: canary",
        "error: canary",
    ] {
        let q = Question::Extract {
            blocks: vec![(0, text.into()), (1, "ok".into())],
        };
        assert_eq!(r.run(&q, vec![], false), (None, vec![]));
    }
    let q = Question::Extract {
        blocks: vec![(0, "ok".into())],
    };
    let (_, calls) = r.run(
        &q,
        vec![
            Ok(json!({"answer":"error: canary","usage":{"output":10}})),
            Ok(json!({"answer":{"spans":[{"start":0,"end":1}]}})),
        ],
        false,
    );
    assert_eq!(calls.len(), 2);
    for (body, _) in calls {
        assert_eq!(body.as_object().unwrap().len(), 2);
        assert!(body["prompt"].as_str().unwrap().contains("ok"));
        assert!(!body.to_string().contains("canary"));
    }
    assert_eq!(r.paid[0].attempt.usage.output, Some(10));
    assert_eq!(r.paid[0].attempt.result, Err(Failure::Invalid));
    assert!(!format!("{:?}", r.paid).contains("canary"));
}

#[test]
fn bind_destination() {
    let mut r = rig(Permission::Ask);
    let q = choice();
    let (effect, op) = r.scope.request(&r.bindings[0], &q, &r.scrubber).unwrap();
    let grant = Review::of(op.clone()).approve(&op, Lifetime::Once).unwrap();
    approve(&mut r.journal, &effect, &grant).unwrap();
    let original = r.bindings[0].clone();
    r.bindings[0].destination = "https://second.invalid".into();
    assert_eq!(r.run(&q, vec![], false), (None, vec![]));
    r.bindings[0] = original.clone();
    r.bindings[0].model = "different".into();
    assert_eq!(r.run(&q, vec![], false), (None, vec![]));
    r.bindings[0] = original;
    let changed = Question::Choose {
        subject: "other".into(),
        ids: vec!["a".into(), "b".into()],
    };
    assert_eq!(r.run(&changed, vec![], false), (None, vec![]));
    assert_eq!(r.run(&q, vec![Err(Failure::Timeout)], false).1.len(), 1);
    assert_eq!(r.run(&q, vec![], false), (None, vec![]));
}

#[test]
fn revoke_in_flight() {
    let mut r = rig(Permission::Allow);
    let (answer, calls) = r.run(
        &choice(),
        vec![Ok(json!({"answer":{"choice":"b"},"usage":{"input":7}}))],
        true,
    );
    assert_eq!((answer, calls.len()), (None, 1));
    assert_eq!(r.paid[0].attempt.result, Err(Failure::Revoked));
    assert_eq!(r.paid[0].attempt.usage.input, Some(7));
}

#[test]
fn cheapest_skips_unapproved_slot() {
    let mut r = rig(Permission::Ask);
    r.config.chain = vec![orbist_system1::Target::CheapestSlotted];
    let mut cheaper = r.bindings[2].clone();
    cheaper.slot.estimated_micros = Some(1);
    cheaper.slot.id = "cheap".into();
    cheaper.model = "cheap".into();
    r.bindings.push(cheaper);
    let q = choice();
    let (effect, op) = r.scope.request(&r.bindings[2], &q, &r.scrubber).unwrap();
    let grant = Review::of(op.clone()).approve(&op, Lifetime::Once).unwrap();
    approve(&mut r.journal, &effect, &grant).unwrap();
    let (answer, calls) = r.run(&q, vec![Ok(json!({"answer":{"choice":"a"}}))], false);
    assert!(answer.is_some());
    assert_eq!(calls[0].0["model"], "last");
}

#[test]
fn disabled_extraction_is_local() {
    let mut r = rig(Permission::Allow);
    let q = Question::Extract {
        blocks: vec![(0, "ok".into())],
    };
    assert_eq!(r.run(&q, vec![], false), (None, vec![]));
}

#[test]
fn binding_revoked_in_flight() {
    let mut r = rig(Permission::Allow);
    r.expires_at = Some(10);
    let (answer, calls) = r.run(
        &choice(),
        vec![Ok(json!({"answer":{"choice":"a"},"usage":{"input":5}}))],
        false,
    );
    assert_eq!((answer, calls.len()), (None, 1));
    assert_eq!(r.paid[0].attempt.result, Err(Failure::Revoked));
    assert_eq!(r.paid[0].attempt.usage.input, Some(5));
}
