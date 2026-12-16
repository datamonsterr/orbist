#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::collections::BTreeMap;

use orbist_domain::recovery::EffectOutcome;
use orbist_engine::{
    Provider,
    execution::{
        self, Admission, EffectError, EffectPhase, ExternalService, Refused, Request, commit,
        effect, invoke, permit, policy_revision, reconcile,
    },
    reconstruct,
};
use orbist_fleet::{Coordinator, Durable, ReplicaError, TurnEvidence};
use orbist_policy::{Operation, Permission};
use orbist_store::{Change, Record, Scope, Store};
use support::{home, scratch};

const ACTION: &str = "git.push";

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

#[derive(Default)]
struct Service {
    calls: u32,
    applied: bool,
    fault: Option<Fault>,
    unanswerable: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    DropCall,
    LoseReply,
}

impl ExternalService for Service {
    fn invoke(&mut self, _: &str, _: &str) -> Option<String> {
        self.calls += 1;
        if self.fault == Some(Fault::DropCall) {
            return None;
        }
        self.applied = true;
        (self.fault != Some(Fault::LoseReply)).then(|| "done".to_owned())
    }

    fn reconcile(&mut self, _: &str) -> (EffectOutcome, Option<String>) {
        match (self.unanswerable, self.applied) {
            (true, _) => (EffectOutcome::Uncertain, None),
            (false, true) => (EffectOutcome::ConfirmedSuccess, Some("done".into())),
            (false, false) => (EffectOutcome::ConfirmedNotApplied, None),
        }
    }
}

struct FailingJournal(Store);

impl FailingJournal {
    fn new(name: &str) -> Self {
        let mut journal = store(name);
        permit(&mut journal, ACTION, Permission::Allow).unwrap();
        Self(journal)
    }
}

impl Durable for FailingJournal {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Durable::records(&self.0, scope)
    }

    fn record(&mut self, _: &[Change]) -> Result<(), ReplicaError> {
        Err(ReplicaError::Unreplicated)
    }
}

fn store(name: &str) -> Store {
    Store::open(&scratch(name).join("orbist.redb")).unwrap()
}

fn perform(
    journal: &mut impl Durable,
    home: &Coordinator,
    service: &mut Service,
    id: &str,
) -> Result<String, EffectError> {
    let peer = home.identity().clone();
    permit_if_writable(journal);
    let operation = Operation {
        actor: "worker".into(),
        project: "global".into(),
        task: "t".into(),
        attempt: "1".into(),
        step: id.into(),
        pin: peer.node_key.0.clone(),
        selection: "local".into(),
        action: ACTION.into(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".into(),
        scope: id.into(),
        destination: "origin".into(),
        policy_revision: policy_revision(journal, ACTION).unwrap(),
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let request = Request {
        effect: id,
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    match commit(journal, home, &request) {
        Ok(Admission::Invoke(committed)) => invoke(journal, service, committed),
        Ok(Admission::Recorded(result)) => Ok(result),
        Err(Refused::Effect(error)) => Err(error),
        Err(refused) => panic!("{refused}"),
    }
}

fn permit_if_writable(journal: &mut impl Durable) {
    let _unwritable = permit(journal, ACTION, Permission::Allow).is_err();
}

#[test]
fn persist_effect_intent() {
    let home = home(&scratch("intent-home"));
    let mut service = Service::default();
    assert!(matches!(
        perform(
            &mut FailingJournal::new("intent"),
            &home,
            &mut service,
            "push-1"
        ),
        Err(EffectError::Journal(_))
    ));
    assert_eq!(service.calls, 0);
}

#[test]
fn uncertain_effects_are_held_and_never_duplicated() {
    let home = home(&scratch("held-home"));
    let mut journal = store("effects");
    let mut service = Service {
        fault: Some(Fault::LoseReply),
        unanswerable: true,
        ..Service::default()
    };
    for _ in 0..2 {
        assert!(matches!(
            perform(&mut journal, &home, &mut service, "push-1"),
            Err(EffectError::Held)
        ));
    }
    assert!(matches!(
        reconcile(&mut journal, &mut service, "push-1"),
        Err(EffectError::Held)
    ));
    service.unanswerable = false;
    reconcile(&mut journal, &mut service, "push-1").unwrap();
    for _ in 0..2 {
        assert_eq!(
            perform(&mut journal, &home, &mut service, "push-1").unwrap(),
            "done"
        );
    }
    assert_eq!(service.calls, 1);
    let journaled = effect(&journal, "push-1").unwrap().unwrap();
    assert_eq!(
        journaled.trail,
        [EffectPhase::Intent, EffectPhase::Confirmed]
    );
}

#[test]
fn a_reconciled_absence_allows_exactly_one_retry() {
    let home = home(&scratch("absent-home"));
    let mut journal = store("absent");
    let mut service = Service {
        fault: Some(Fault::DropCall),
        ..Service::default()
    };
    assert!(matches!(
        perform(&mut journal, &home, &mut service, "pay"),
        Err(EffectError::Held)
    ));
    reconcile(&mut journal, &mut service, "pay").unwrap();
    service.fault = None;
    perform(&mut journal, &home, &mut service, "pay").unwrap();
    perform(&mut journal, &home, &mut service, "pay").unwrap();
    assert_eq!(service.calls, 2);
    assert_eq!(
        effect(&journal, "pay").unwrap().unwrap().trail,
        [
            EffectPhase::Intent,
            EffectPhase::Absent,
            EffectPhase::Confirmed
        ]
    );
}

#[test]
fn a_retry_that_loses_its_reply_is_held_again() {
    let home = home(&scratch("lost-home"));
    let mut journal = store("retry-lost");
    let mut service = Service {
        fault: Some(Fault::DropCall),
        ..Service::default()
    };
    assert!(perform(&mut journal, &home, &mut service, "pay").is_err());
    reconcile(&mut journal, &mut service, "pay").unwrap();
    service.fault = Some(Fault::LoseReply);
    for _ in 0..2 {
        assert!(matches!(
            perform(&mut journal, &home, &mut service, "pay"),
            Err(EffectError::Held)
        ));
    }
    assert_eq!(service.calls, 2);
    reconcile(&mut journal, &mut service, "pay").unwrap();
    assert_eq!(
        perform(&mut journal, &home, &mut service, "pay").unwrap(),
        "done"
    );
    assert_eq!(service.calls, 2);
}

#[test]
fn legacy_interrupted_attempt_starts_with_a_full_recovery_budget() {
    let known: orbist_engine::execution::Interrupted = serde_json::from_str(
        r#"{"task":"legacy","point":"saved","finished":false,"resumed_in":1}"#,
    )
    .unwrap();
    assert_eq!(known.consecutive_recoveries, 0);
    assert_eq!(
        known.recovery_state,
        orbist_domain::recovery::RecoveryState::Interrupted
    );
}

#[test]
fn legacy_recoveries_persist_across_store_reloads() {
    let path = scratch("legacy-reload").join("orbist.redb");
    let journal = Store::open(&path).unwrap();
    journal
        .apply(&[Change::Put(Record {
            scope: Scope::Engine,
            key: "recovery/task/legacy".into(),
            updated_at: 0,
            value: serde_json::json!({
                "task": "legacy", "point": "saved", "finished": false, "resumed_in": 0
            }),
        })])
        .unwrap();
    drop(journal);
    for expected in [1, 2, 3, 3] {
        let mut journal = Store::open(&path).unwrap();
        execution::record_start(&mut journal, "crash").unwrap();
        execution::dispatch_recovery(&mut journal, "legacy").unwrap();
        drop(journal);
        let journal = Store::open(&path).unwrap();
        let attempt = execution::attempts(&journal).unwrap().remove(0);
        assert_eq!(attempt.consecutive_recoveries, expected);
        assert_eq!(attempt.resumed_from(), "legacy:saved");
        assert_eq!(execution::interrupted(&journal).unwrap(), []);
    }
}

#[test]
fn duplicate_dispatch_charges_only_once_per_restart() {
    let mut journal = store("duplicate-dispatch");
    execution::start_attempt(&mut journal, "task").unwrap();
    execution::record_start(&mut journal, "crash").unwrap();
    for _ in 0..2 {
        execution::dispatch_recovery(&mut journal, "task").unwrap();
    }
    let known = execution::attempts(&journal).unwrap();
    assert_eq!(known[0].consecutive_recoveries, 1);
}

#[test]
fn stale_dispatch_cannot_recover_a_newer_attempt() {
    let mut journal = store("newer-attempt");
    execution::save_point(&mut journal, "task", "old").unwrap();
    execution::record_start(&mut journal, "crash").unwrap();
    let stale = execution::interrupted(&journal).unwrap().remove(0);
    execution::finish_attempt(&mut journal, &stale.task).unwrap();
    execution::save_point(&mut journal, &stale.task, "new").unwrap();
    assert_eq!(execution::interrupted(&journal).unwrap(), []);
    execution::dispatch_recovery(&mut journal, &stale.task).unwrap();
    assert_eq!(execution::resumed(&journal).unwrap(), Vec::<String>::new());
    assert_eq!(execution::interrupted(&journal).unwrap(), []);
    let known = execution::attempts(&journal).unwrap();
    assert_eq!(known[0].consecutive_recoveries, 0);
    execution::record_start(&mut journal, "reboot").unwrap();
    assert_eq!(execution::interrupted(&journal).unwrap(), known);
    execution::dispatch_recovery(&mut journal, &stale.task).unwrap();
    assert_eq!(execution::resumed(&journal).unwrap(), ["task:new"]);
}

#[test]
fn stop_between_scan_and_dispatch_does_not_spend_a_recovery() {
    let mut journal = store("interrupted-stop");
    execution::start_attempt(&mut journal, "task").unwrap();
    execution::record_start(&mut journal, "crash").unwrap();
    let interrupted = execution::interrupted(&journal).unwrap().remove(0);
    execution::request_stop(&mut journal, &interrupted.task).unwrap();
    execution::dispatch_recovery(&mut journal, &interrupted.task).unwrap();
    execution::record_start(&mut journal, "reboot").unwrap();
    assert_eq!(execution::interrupted(&journal).unwrap(), []);
    assert_eq!(execution::resumed(&journal).unwrap(), Vec::<String>::new());
    let known = execution::attempts(&journal).unwrap();
    assert_eq!(known[0].consecutive_recoveries, 0);
    assert_eq!(
        known[0].recovery_state,
        orbist_domain::recovery::RecoveryState::Stopped
    );
}

#[test]
fn unknown_saved_run_states_fail_closed_without_losing_the_list() {
    use orbist_engine::desktop::RunState;
    for legacy in [r#""Archived""#, r#""Snoozed""#] {
        assert_eq!(
            serde_json::from_str::<orbist_domain::recovery::RecoveryState>(legacy).unwrap(),
            orbist_domain::recovery::RecoveryState::Settled
        );
    }
    let states: Vec<RunState> =
        serde_json::from_str(r#"["WaitingOnUser","FutureHold","Done"]"#).unwrap();
    assert_eq!(
        states,
        [RunState::WaitingOnUser, RunState::Failed, RunState::Done]
    );
}

#[test]
fn explicit_start_resets_a_stale_stopped_or_capped_attempt() {
    use orbist_domain::recovery::RecoveryState;
    for stop in [true, false] {
        let mut journal = store("explicit-start");
        execution::start_attempt(&mut journal, "task").unwrap();
        for _ in 0..3 {
            execution::record_start(&mut journal, "crash").unwrap();
            execution::dispatch_recovery(&mut journal, "task").unwrap();
        }
        if stop {
            execution::request_stop(&mut journal, "task").unwrap();
        }
        assert_eq!(
            execution::attempts(&journal).unwrap()[0].consecutive_recoveries,
            3
        );
        execution::start_attempt(&mut journal, "task").unwrap();
        let known = execution::attempts(&journal).unwrap().remove(0);
        assert_eq!(known.consecutive_recoveries, 0);
        assert_eq!(known.recovery_state, RecoveryState::Interrupted);
        assert_eq!(execution::interrupted(&journal).unwrap(), []);
    }
}

#[test]
fn simulator_dispatch_writes_the_queue_and_count_in_one_batch() {
    struct Inspect(Store);
    impl Durable for Inspect {
        fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
            Durable::records(&self.0, scope)
        }
        fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
            assert!(changes.iter().any(|c| matches!(c, Change::Put(r)
                if r.key == "desktop/run/task" && r.value["state"] == "Waiting")));
            assert!(changes.iter().any(|c| matches!(c, Change::Put(r)
                if r.key == "recovery/task/task" && r.value["consecutive_recoveries"] == 1)));
            Err(ReplicaError::Unreplicated)
        }
    }
    let mut journal = store("sim-dispatch");
    execution::start_attempt(&mut journal, "task").unwrap();
    execution::record_start(&mut journal, "crash").unwrap();
    let mut journal = Inspect(journal);
    assert!(matches!(
        execution::dispatch_recovery(&mut journal, "task"),
        Err(ReplicaError::Unreplicated)
    ));
    assert_eq!(
        execution::attempts(&journal).unwrap()[0].consecutive_recoveries,
        0
    );
}
