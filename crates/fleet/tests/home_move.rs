#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::scratch;
use orbist_fleet::{HomeMove, MoveError, MoveStatus, MoveStep, StartupPhase};
use orbist_store::Store;

#[test]
fn six_steps_reopen_mid_move_and_never_go_backwards() {
    let path = scratch("move").join("orbist.redb");
    let mut store = Store::open(&path).unwrap();
    let mut moving = HomeMove::start(&mut store, "m1", "desk", "server").unwrap();
    assert_eq!(MoveStep::ALL.len(), 6);
    for (index, step) in MoveStep::ALL.into_iter().enumerate().skip(1) {
        moving.advance(&mut store, step, None).unwrap();
        drop(store);
        store = Store::open(&path).unwrap();
        moving = HomeMove::load(&store, "m1").unwrap().unwrap();
        assert_eq!(moving.step, step);
        let progress = moving.progress();
        let steps = progress.steps.unwrap();
        assert_eq!(steps.iter().filter(|step| step.done).count(), index);
    }
    for phase in [StartupPhase::Checking, StartupPhase::Cloning] {
        moving
            .advance(&mut store, MoveStep::Startup, Some(phase))
            .unwrap();
    }
    assert!(matches!(
        moving.advance(&mut store, MoveStep::LiveCopy, None),
        Err(MoveError::Backwards)
    ));
    assert!(matches!(
        moving.advance(
            &mut store,
            MoveStep::Startup,
            Some(StartupPhase::Installing)
        ),
        Err(MoveError::Backwards)
    ));
    assert_eq!(moving.receiver, Some(StartupPhase::Cloning));
    moving.complete(&mut store).unwrap();
    assert!(matches!(
        moving.cancel(&mut store),
        Err(MoveError::Finished)
    ));
}

#[test]
fn a_cancelled_move_keeps_the_source_and_can_be_retried() {
    let mut store = Store::open(&scratch("cancel").join("orbist.redb")).unwrap();
    let mut moving = HomeMove::start(&mut store, "m1", "desk", "server").unwrap();
    assert_eq!(moving.writer(), Some("desk"));
    moving.cancel(&mut store).unwrap();
    assert_eq!(moving.writer(), Some("desk"));
    let retried = HomeMove::start(&mut store, "m2", "desk", "server").unwrap();
    assert_eq!(retried.step, MoveStep::Tasks);
    assert!(matches!(
        HomeMove::start(&mut store, "m3", "desk", "other"),
        Err(MoveError::Busy)
    ));
}

#[test]
fn a_takeover_during_a_move_lets_the_new_home_move_again() {
    let mut store = Store::open(&scratch("takeover").join("orbist.redb")).unwrap();
    HomeMove::start(&mut store, "m1", "desk", "server").unwrap();
    let again = HomeMove::start(&mut store, "m2", "spare", "server").unwrap();
    assert_eq!(again.source, "spare");
    let stale = HomeMove::load(&store, "m1").unwrap().unwrap();
    assert_eq!(stale.status, MoveStatus::Cancelled);
}
