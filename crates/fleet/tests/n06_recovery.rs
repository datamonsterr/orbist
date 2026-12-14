#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::{fs, path::Path, time::Instant};

use common::scratch;
use orbist_domain::{recovery::EffectOutcome, tasks::AttemptId};
use orbist_fleet::{
    Checkpoint, Durable, EffectError, EffectPhase, ExternalService, ReplicaError, TurnEvidence,
    capture, effect, perform, reconcile, restore,
};
use orbist_store::{Change, Record, Scope, Store};

fn store(name: &str) -> Store {
    Store::open(&scratch(name).join("orbist.redb")).unwrap()
}

fn evidence() -> TurnEvidence {
    TurnEvidence {
        attempt: AttemptId("1".into()),
        objective: "fix the parser".into(),
        acceptance: vec!["tests pass".into()],
        completed: vec!["reproduced".into()],
        tool_results: vec!["cargo test: 1 failed".into()],
        provider_session: Some("provider/session-7".into()),
        artifacts: vec!["artifact://log".into()],
    }
}

fn write(root: &Path, name: &str, content: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

#[test]
fn capture_turn_evidence() {
    let work = scratch("turn");
    write(&work, "src/parser.rs", "fixed");
    let mut target = store("turn-copy");
    capture(&work, evidence(), &mut target, 10).unwrap();
    let saved = Checkpoint::latest(&target, &AttemptId("1".into()))
        .unwrap()
        .unwrap();
    assert_eq!(saved.evidence, evidence());
    assert_eq!(saved.files.keys().collect::<Vec<_>>(), ["src/parser.rs"]);
}

#[test]
fn skip_unchanged_caches() {
    let work = scratch("unchanged");
    write(&work, "a.txt", "one");
    write(&work, "b.txt", "two");
    write(&work, "target/debug/big", "cache");
    write(&work, "node_modules/x/index.js", "cache");
    let mut target = store("unchanged-copy");
    let first = capture(&work, evidence(), &mut target, 1).unwrap();
    assert_eq!(first.transferred, ["a.txt", "b.txt"]);
    let second = capture(&work, evidence(), &mut target, 2).unwrap();
    assert_eq!(second.transferred, Vec::<String>::new());
    write(&work, "b.txt", "three");
    write(&work, "target/debug/big", "rebuilt");
    let third = capture(&work, evidence(), &mut target, 3).unwrap();
    assert_eq!(third.transferred, ["b.txt"]);
}

#[test]
fn a_copy_is_recoverable_within_the_target() {
    let work = scratch("lag");
    for n in 0..200 {
        write(&work, &format!("f{n}.txt"), &"x".repeat(4096));
    }
    let mut target = store("lag-copy");
    let edited = Instant::now();
    capture(&work, evidence(), &mut target, 1).unwrap();
    let saved = Checkpoint::latest(&target, &AttemptId("1".into()))
        .unwrap()
        .unwrap();
    let recovered = scratch("lag-restored");
    restore(&target, &saved, &recovered).unwrap();
    assert!(edited.elapsed() < orbist_fleet::RECOVERY_TARGET);
    assert_eq!(
        fs::read_to_string(recovered.join("f199.txt"))
            .unwrap()
            .len(),
        4096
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

struct FailingJournal;

impl Durable for FailingJournal {
    fn records(&self, _: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(Vec::new())
    }

    fn record(&mut self, _: &[Change]) -> Result<(), ReplicaError> {
        Err(ReplicaError::Unreplicated)
    }
}

#[test]
fn persist_effect_intent() {
    let mut service = Service::default();
    assert!(matches!(
        perform(&mut FailingJournal, &mut service, "push-1", "git push"),
        Err(EffectError::Journal(_))
    ));
    assert_eq!(service.calls, 0);
}

#[test]
fn uncertain_effects_are_held_and_never_duplicated() {
    let mut journal = store("effects");
    let mut service = Service {
        fault: Some(Fault::LoseReply),
        unanswerable: true,
        ..Service::default()
    };
    for _ in 0..2 {
        assert!(matches!(
            perform(&mut journal, &mut service, "push-1", "git push"),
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
            perform(&mut journal, &mut service, "push-1", "git push").unwrap(),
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
    let mut journal = store("absent");
    let mut service = Service {
        fault: Some(Fault::DropCall),
        ..Service::default()
    };
    assert!(matches!(
        perform(&mut journal, &mut service, "pay", "pay"),
        Err(EffectError::Held)
    ));
    reconcile(&mut journal, &mut service, "pay").unwrap();
    service.fault = None;
    perform(&mut journal, &mut service, "pay", "pay").unwrap();
    perform(&mut journal, &mut service, "pay", "pay").unwrap();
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

fn git(root: &Path, arguments: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .arg("-C")
        .arg(root)
        .args(arguments)
        .output()
        .unwrap()
        .status;
    assert!(status.success(), "git {arguments:?}");
}

#[test]
fn a_repository_restores_uncommitted_edits_on_its_base() {
    let work = scratch("repo");
    git(&work, &["init", "-q"]);
    write(&work, "kept.txt", "base");
    write(&work, "gone.txt", "base");
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-qm", "base"]);
    write(&work, "kept.txt", "staged");
    git(&work, &["add", "kept.txt"]);
    write(&work, "new.txt", "unstaged");
    fs::remove_file(work.join("gone.txt")).unwrap();

    let mut target = store("repo-copy");
    capture(&work, evidence(), &mut target, 1).unwrap();
    let saved = Checkpoint::latest(&target, &AttemptId("1".into()))
        .unwrap()
        .unwrap();
    assert!(saved.base.is_some());
    let recovered = scratch("repo-restored");
    restore(&target, &saved, &recovered).unwrap();
    assert_eq!(
        fs::read_to_string(recovered.join("kept.txt")).unwrap(),
        "staged"
    );
    assert_eq!(
        fs::read_to_string(recovered.join("new.txt")).unwrap(),
        "unstaged"
    );
    assert!(!recovered.join("gone.txt").exists());
}

#[test]
fn a_restored_repository_keeps_the_staged_content() {
    let work = scratch("staged");
    git(&work, &["init", "-q"]);
    write(&work, "base.txt", "base");
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-qm", "base"]);
    write(&work, "base.txt", "staged");
    git(&work, &["add", "base.txt"]);
    write(&work, "base.txt", "edited again");

    let mut target = store("staged-copy");
    capture(&work, evidence(), &mut target, 1).unwrap();
    let saved = Checkpoint::latest(&target, &AttemptId("1".into()))
        .unwrap()
        .unwrap();
    let recovered = scratch("staged-restored");
    restore(&target, &saved, &recovered).unwrap();
    let indexed = std::process::Command::new("git")
        .arg("-C")
        .arg(&recovered)
        .args(["show", ":base.txt"])
        .output()
        .unwrap();
    assert_eq!(indexed.stdout, b"staged");
    assert_eq!(
        fs::read_to_string(recovered.join("base.txt")).unwrap(),
        "edited again"
    );
}

#[test]
fn a_retry_that_loses_its_reply_is_held_again() {
    let mut journal = store("retry-lost");
    let mut service = Service {
        fault: Some(Fault::DropCall),
        ..Service::default()
    };
    assert!(perform(&mut journal, &mut service, "pay", "pay").is_err());
    reconcile(&mut journal, &mut service, "pay").unwrap();
    service.fault = Some(Fault::LoseReply);
    for _ in 0..2 {
        assert!(matches!(
            perform(&mut journal, &mut service, "pay", "pay"),
            Err(EffectError::Held)
        ));
    }
    assert_eq!(service.calls, 2);
    reconcile(&mut journal, &mut service, "pay").unwrap();
    assert_eq!(
        perform(&mut journal, &mut service, "pay", "pay").unwrap(),
        "done"
    );
    assert_eq!(service.calls, 2);
}
