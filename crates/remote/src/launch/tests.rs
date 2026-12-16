use super::*;
use AdmitDecision::{Admitted, Answer};
use TargetAnswer::{Refused, Settled};

const T0: u64 = 1_790_000_000_000;

fn worker() -> Worker {
    Worker::new("mac-studio".into(), "node-a".into(), 1)
}

fn ctx() -> AdmitContext {
    AdmitContext {
        now_ms: T0,
        cordoned: false,
        live: 0,
        max_threads: None,
    }
}

fn first_send() -> Dispatch {
    Dispatch {
        target: "mac-studio".to_owned(),
        key: PlacementKey {
            owner_key: "goal:g1".to_owned(),
            attempt: 3,
            issued_at_ms: 1_790_000_000_000,
            fence: 41,
        },
        payload_json: r#"{"prompt":"first"}"#.to_owned(),
    }
}

fn started() -> Outcome {
    Outcome::Started {
        thread_id: "t1".into(),
        run_id: "r1".into(),
    }
}

#[test]
fn ten_minutes_ahead_is_the_future_limit_and_25_days_back_the_expiry() {
    for (issued, expected) in [
        (T0 + FUTURE_MS + 1, Answer(Refused(AdmitRefusal::Future))),
        (
            T0 - ADMIT_WINDOW_MS - 1,
            Answer(Refused(AdmitRefusal::Expired)),
        ),
        (T0 + FUTURE_MS, Admitted),
        (T0 - ADMIT_WINDOW_MS, Admitted),
    ] {
        let mut send = first_send();
        send.key.issued_at_ms = issued;
        assert_eq!(worker().admit("node-a", 1, &send, &ctx()), expected);
    }
}

#[test]
fn pending_plus_live_work_at_max_threads_is_full_and_a_retry_of_the_last_slot_joins() {
    let mut w = worker();
    let free = AdmitContext {
        max_threads: Some(2),
        live: 1,
        ..ctx()
    };
    let mut send = first_send();
    assert_eq!(w.admit("node-a", 1, &send, &free), Admitted);
    assert_eq!(
        w.admit("node-a", 1, &send, &free),
        Answer(TargetAnswer::Pending)
    );
    send.key.attempt += 1;
    assert!(matches!(
        w.admit("node-a", 1, &send, &free),
        Answer(Settled(Outcome::NotStarted {
            refused: Some(FencedRefusal::Full),
            ..
        }))
    ));
}

#[test]
fn a_resend_from_another_placer_after_failover_finds_the_first_placers_row()
-> serde_json::Result<()> {
    let full = AdmitContext {
        max_threads: Some(0),
        ..ctx()
    };
    let closed = AdmitContext {
        cordoned: true,
        ..ctx()
    };
    for (first, refusal) in [
        (full, Some(FencedRefusal::Full)),
        (closed, Some(FencedRefusal::Cordoned)),
        (ctx(), None),
    ] {
        let mut w = worker();
        let send = first_send();
        let initial = w.admit("node-a", 1, &send, &first);
        let replay = if refusal.is_some() {
            assert!(
                matches!(&initial, Answer(Settled(Outcome::NotStarted { refused, .. })) if *refused == refusal)
            );
            assert!(!w.finish(&send, started()));
            initial
        } else {
            assert_eq!(initial, Admitted);
            Answer(TargetAnswer::Pending)
        };
        assert!(w.handoff("node-b".into(), 2));
        let mut w: Worker = serde_json::from_slice(&serde_json::to_vec(&w)?)?;
        assert!(!w.handoff("node-a".into(), 2));
        for (name, term) in [("node-a", 1), ("node-a", 2), ("node-b", 1)] {
            assert_eq!(
                w.admit(name, term, &send, &ctx()),
                Answer(Refused(AdmitRefusal::StaleCoordinator))
            );
        }
        assert_eq!(w.admit("node-b", 2, &send, &ctx()), replay);
        let mut other = send.clone();
        other.payload_json.push(' ');
        assert_eq!(
            w.admit("node-b", 2, &other, &ctx()),
            Answer(TargetAnswer::Conflicting)
        );
        assert!(!w.finish(&other, started()));
    }
    Ok(())
}

#[test]
fn recover_resends_an_unknown_attempt_only_to_its_own_target() -> serde_json::Result<()> {
    assert_eq!(recover(None), RecoverStep::NotSent);
    let send = first_send();
    let mut a = RecordedAttempt::new(send.clone());
    for answer in [
        TargetAnswer::NoAnswer,
        Refused(AdmitRefusal::Expired),
        Refused(AdmitRefusal::Future),
        Refused(AdmitRefusal::PlacerBound),
        TargetAnswer::Conflicting,
        TargetAnswer::Pending,
        TargetAnswer::StoreUnavailable,
    ] {
        assert!(!a.settle(&send, answer));
        a = serde_json::from_slice(&serde_json::to_vec(&a)?)?;
        assert_eq!(recover(Some(&a)), RecoverStep::Send(&send));
    }
    let mut other = send.clone();
    other.target = "elsewhere".into();
    assert_eq!(
        worker().admit("node-a", 1, &other, &ctx()),
        Answer(Refused(AdmitRefusal::WrongWorker))
    );
    assert!(!a.settle(&other, Settled(started())));
    assert!(a.settle(&send, Settled(started())));
    assert!(!a.settle(
        &send,
        Settled(Outcome::NotStarted {
            reason: "late".into(),
            refused: None
        })
    ));
    assert_eq!(recover(Some(&a)), RecoverStep::Done(&started()));
    Ok(())
}

#[test]
fn only_pending_work_can_be_counted() {
    let mut w = worker();
    let send = first_send();
    assert!(!w.finish(&send, started()));
    assert_eq!(w.admit("node-a", 1, &send, &ctx()), Admitted);
    assert!(w.finish(&send, started()));
    assert!(!w.finish(&send, started()));
    assert_eq!(
        w.admit("node-a", 1, &send, &ctx()),
        Answer(Settled(started()))
    );
}

#[test]
fn pruning_keeps_pending_work_and_rejects_late_copies_after_restart() -> serde_json::Result<()> {
    let mut w = worker();
    let send = first_send();
    assert_eq!(w.admit("node-a", 1, &send, &ctx()), Admitted);
    w.prune(T0);
    assert!(w.finish(&send, started()));
    w.prune(T0);
    let mut w: Worker = serde_json::from_slice(&serde_json::to_vec(&w)?)?;
    w.prune(T0 - 1);
    assert_eq!(
        w.admit("node-a", 1, &send, &ctx()),
        Answer(Refused(AdmitRefusal::Expired))
    );
    Ok(())
}

#[test]
fn stored_decisions_are_checked_after_authority_and_before_load()
-> Result<(), Box<dyn std::error::Error>> {
    let mut w = worker();
    let first = w.reserve("node-a", 1, "mac-studio", [1; 32], None, || (0, ctx()));
    let Ok(row) = first else {
        return Err("first offer was refused".into());
    };
    let row = serde_json::from_slice(&serde_json::to_vec(&row)?)?;
    assert!(w.handoff("node-b".into(), 2));
    let mut reads = 0;
    let mut replay = |home, term, target, digest| {
        w.reserve(home, term, target, digest, Some(&row), || {
            reads += 1;
            (1, ctx())
        })
    };
    assert_eq!(
        replay("node-a", 1, "mac-studio", [1; 32]),
        Err(Refused(AdmitRefusal::StaleCoordinator))
    );
    assert_eq!(
        replay("node-b", 2, "other", [1; 32]),
        Err(Refused(AdmitRefusal::WrongWorker))
    );
    assert_eq!(
        replay("node-b", 2, "mac-studio", [2; 32]),
        Err(TargetAnswer::Conflicting)
    );
    assert_eq!(
        replay("node-b", 2, "mac-studio", [1; 32]),
        Err(TargetAnswer::Pending)
    );
    assert_eq!(reads, 0);
    Ok(())
}

#[test]
fn lost_refusal_requires_confirmation_before_reassignment_and_fences_late_duplicates()
-> serde_json::Result<()> {
    let send = first_send();
    let mut first = worker();
    let mut recorded = RecordedAttempt::new(send.clone());
    let refusal = first.admit(
        "node-a",
        1,
        &send,
        &AdmitContext {
            cordoned: true,
            ..ctx()
        },
    );
    assert!(matches!(
        refusal,
        Answer(Settled(Outcome::NotStarted {
            refused: Some(FencedRefusal::Cordoned),
            ..
        }))
    ));
    assert!(!recorded.settle(&send, TargetAnswer::NoAnswer));
    recorded = serde_json::from_slice(&serde_json::to_vec(&recorded)?)?;
    first = serde_json::from_slice(&serde_json::to_vec(&first)?)?;
    assert_eq!(recover(Some(&recorded)), RecoverStep::Send(&send));
    let replay = first.admit("node-a", 1, &send, &ctx());
    assert_eq!(replay, refusal);
    let Answer(answer) = replay else {
        unreachable!()
    };
    assert!(recorded.settle(&send, answer));
    assert!(matches!(
        recover(Some(&recorded)),
        RecoverStep::Done(Outcome::NotStarted { .. })
    ));

    let mut next = send.clone();
    next.target = "second".into();
    next.key.attempt += 1;
    let mut second = Worker::new(next.target.clone(), "node-a".into(), 1);
    assert_eq!(second.admit("node-a", 1, &next, &ctx()), Admitted);
    assert!(second.finish(&next, started()));
    assert_eq!(first.admit("node-a", 1, &send, &ctx()), refusal);
    assert!(!first.finish(&send, started()));
    Ok(())
}
