#[allow(clippy::unwrap_used)]
#[path = "../../engine/tests/system1/mod.rs"]
mod system1;
use orbist_engine::execution::provider::Chain;
use orbist_policy::Permission;
use orbist_system1::{Failure, Output, compress};
use serde_json::json;
use std::cell::Cell;
use system1::*;

#[test]
fn revoke_during_extraction() {
    let mut r = rig(Permission::Allow);
    r.config.compress = true;
    r.config.extract = true;
    r.config.limits.output_bytes = 128;
    let original = Output {
        stdout: "ok\n".repeat(500).into_bytes(),
        stderr: b"error: failed\n".to_vec(),
        exit: Some(1),
    };
    let clock = Cell::new(0);
    let mut wire = Wire {
        clock: &clock,
        home: &r.home,
        calls: vec![],
        responses: vec![Ok(
            json!({"answer":{"spans":[{"start":1,"end":2}]},"usage":{"input":7,"output":2}}),
        )],
        revoke: true,
    };
    let mut chain = Chain {
        journal: &mut r.journal,
        home: &r.home,
        context: &r.scope,
        config: &r.config,
        bindings: &r.bindings,
        authorize: &|_, _| Ok(()),
        vault: &r.keys,
        scrubber: &r.scrubber,
        transport: &mut wire,
        remaining_ms: &|| 100 - clock.get(),
        record: &mut |paid| r.paid.push(paid),
    };
    let spans = chain.extraction(&original);
    assert_eq!(spans, None);
    assert_eq!(clock.get(), 10);
    assert_eq!(wire.calls.len(), 1);
    assert_eq!(r.paid.len(), 1);
    assert_eq!(r.paid[0].attempt.result, Err(Failure::Revoked));
    assert_eq!(r.paid[0].attempt.usage.input, Some(7));
    assert_eq!(r.paid[0].attempt.usage.output, Some(2));
    let local = compress(&original, 128, spans.as_deref());
    assert!(local.stdout.len() < original.stdout.len());
    assert_eq!(local.stderr, original.stderr);
    let (answer, calls) = r.run(&choice(), vec![], false);
    assert!(answer.is_none() && calls.is_empty());
}

#[test]
fn outage_stops_at_deadline() {
    let mut rig = rig(Permission::Allow);
    rig.config.limits.deadline_ms = 20;
    let (answer, calls) = rig.run(
        &choice(),
        vec![Err(Failure::Unavailable), Err(Failure::Timeout)],
        false,
    );
    assert_eq!(answer, None);
    assert_eq!(calls.iter().map(|c| c.1).collect::<Vec<_>>(), [20, 10]);
    assert_eq!(rig.paid.len(), 2);
}
