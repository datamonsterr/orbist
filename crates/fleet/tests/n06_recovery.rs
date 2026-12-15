#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::{fs, path::Path, time::Instant};

use common::scratch;
use orbist_domain::tasks::AttemptId;
use orbist_fleet::{Checkpoint, TurnEvidence, capture, restore};
use orbist_store::Store;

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
    assert_eq!(
        saved.files.keys().collect::<Vec<_>>(),
        [Path::new("src").join("parser.rs").to_str().unwrap()]
    );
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
