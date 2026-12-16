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

#[test]
fn checkpoint_folder_turns_refuse_restore_before_writing() {
    use orbist_fleet::checkpoint::{
        CheckpointError,
        checkout::{Alternative, Reservation},
    };
    let folder = scratch("busy-folder");
    write(&folder, "note", "before");
    let mut copy = store("busy-copy");
    capture(&folder, evidence(), &mut copy, 1).unwrap();
    let mut saved = Checkpoint::latest(&copy, &AttemptId("1".into()))
        .unwrap()
        .unwrap();
    write(&folder, "note", "after");
    let first = Reservation::turn(&folder, "alpha").unwrap();
    let second = Reservation::turn(&folder.join("."), "beta").unwrap();
    let CheckpointError::Busy(busy) = restore(&copy, &saved, &folder).unwrap_err() else {
        panic!("expected busy checkout");
    };
    assert_eq!(busy.runs, ["alpha", "beta"]);
    assert_eq!(busy.alternative, Alternative::RewindConversationOnly);
    assert_eq!(fs::read_to_string(folder.join("note")).unwrap(), "after");
    let CheckpointError::Busy(busy) =
        orbist_fleet::checkpoint::restore_except(&copy, &saved, &folder, Some("alpha"))
            .unwrap_err()
    else {
        panic!("expected another run")
    };
    assert_eq!(busy.runs, ["beta"]);
    drop(second);
    orbist_fleet::checkpoint::restore_except(&copy, &saved, &folder, Some("alpha")).unwrap();
    assert_eq!(fs::read_to_string(folder.join("note")).unwrap(), "before");
    drop(first);

    saved.files.insert("note".into(), "missing".into());
    let result = restore(&copy, &saved, &folder);
    assert!(
        matches!(result, Err(CheckpointError::Invalid(_))),
        "{result:?}"
    );
    let _retry = Reservation::restore(&folder, None).unwrap();
}

#[test]
fn checkpoint_turn_waits_for_restore_and_reclaims_crashed_owner() {
    use orbist_fleet::checkpoint::checkout::Reservation;
    use std::{process::Command, sync::mpsc, thread, time::Duration};
    const CHILD: &str = "ORBIST_TEST_RESTORE_PATH";
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args([
        "--exact",
        "checkpoint_turn_waits_for_restore_and_reclaims_crashed_owner",
    ]);
    let Some(path) = std::env::var_os(CHILD) else {
        let root = scratch("crashed-restore");
        let status = child
            .env(CHILD, root.join("checkout"))
            .env(
                orbist_fleet::checkpoint::checkout::LEASES_ENV,
                root.join("leases"),
            )
            .status()
            .unwrap();
        assert!(status.success());
        return;
    };
    let folder = std::path::PathBuf::from(path);
    if std::env::var_os("ORBIST_TEST_CRASH_OWNER").is_some() {
        let _owner = Reservation::restore(&folder, None).unwrap();
        std::process::exit(17);
    }
    let status = child.env("ORBIST_TEST_CRASH_OWNER", "1").status().unwrap();
    assert_eq!(status.code(), Some(17));
    let registry = std::env::var_os(orbist_fleet::checkpoint::checkout::LEASES_ENV).unwrap();
    let orphan = fs::read_dir(registry)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|file| file.extension().is_some_and(|ext| ext == "lease"))
        .unwrap();
    assert!(orphan.with_extension("meta").exists());
    let owner = Reservation::restore(&folder, None).unwrap();
    assert!(!orphan.exists() && !orphan.with_extension("meta").exists());
    let (tx, rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        tx.send(false).unwrap();
        let _turn = Reservation::turn(&folder, "next").unwrap();
        tx.send(true).unwrap();
    });
    assert!(!rx.recv().unwrap());
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    drop(owner);
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    worker.join().unwrap();
}

#[test]
fn concurrent_restores_have_one_winner_and_never_admit_a_turn() {
    use orbist_fleet::checkpoint::{
        CheckpointError,
        checkout::{Reservation, Wait},
    };
    use std::{sync::Barrier, thread, time::Duration};
    let work = scratch("racing-restores");
    let start = Barrier::new(8);
    let results = thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    Reservation::restore(&work, None)
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(CheckpointError::Busy(_))))
            .count(),
        7
    );
    let wait = Wait {
        timeout: Duration::ZERO,
        stop: None,
    };
    let error = Reservation::turn_waiting(&work.join("missing/sub"), "next", &wait)
        .err()
        .unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    drop(results);
    let _turn = Reservation::turn(&work, "next").unwrap();
}

#[test]
fn folder_restore_does_not_escape_to_an_ancestor_repo() {
    use orbist_fleet::checkpoint::{CheckpointError, checkout::Reservation};
    let root = scratch("dotfiles");
    fs::create_dir(root.join(".git")).unwrap();
    let work = root.join("one");
    let other = root.join("two");
    fs::create_dir_all(work.join("sub/.git")).unwrap();
    fs::create_dir(&other).unwrap();
    let _turn = Reservation::turn(&work.join("sub"), "nested").unwrap();
    let _unrelated = Reservation::restore(&other, None).unwrap();
    assert!(
        matches!(Reservation::restore(&work, None), Err(CheckpointError::Busy(busy)) if busy.runs == ["nested"])
    );
}

#[test]
fn a_missing_destination_is_reserved_before_git_metadata_appears() {
    use orbist_fleet::checkpoint::{CheckpointError, checkout::Reservation};
    let work = scratch("missing-checkout").join("new/tree");
    let turn = Reservation::turn(&work.join("submodule"), "nested").unwrap();
    assert!(matches!(
        Reservation::tree(&work, None),
        Err(CheckpointError::Busy(_))
    ));
    fs::create_dir_all(work.join(".git")).unwrap();
    fs::create_dir(work.join("submodule")).unwrap();
    fs::write(
        work.join("submodule/.git"),
        "gitdir: ../.git/modules/submodule",
    )
    .unwrap();
    assert!(matches!(
        Reservation::restore(&work, None),
        Err(CheckpointError::Busy(_))
    ));
    drop(turn);
    let _restore = Reservation::restore(&work, None).unwrap();
}

#[cfg(unix)]
#[test]
fn symlink_loop_is_an_error_and_releases_the_gate() {
    use orbist_fleet::checkpoint::checkout::Reservation;
    let root = scratch("symlink-loop");
    std::os::unix::fs::symlink("loop", root.join("loop")).unwrap();
    assert!(Reservation::restore(&root.join("loop/missing"), None).is_err());
    let _turn = Reservation::turn(&root, "unaffected").unwrap();
}

#[cfg(unix)]
#[test]
fn missing_home_degrades_and_environment_override_restores_coverage() {
    use orbist_fleet::checkpoint::checkout::{LEASES_ENV, Reservation};
    const CHILD: &str = "ORBIST_TEST_NO_HOME";
    if let Some(path) = std::env::var_os(CHILD) {
        let work = Path::new(&path);
        let lease = Reservation::turn(work, "live").unwrap();
        assert_eq!(
            lease.degraded().is_some(),
            std::env::var_os(LEASES_ENV).is_none()
        );
        assert!(Reservation::restore(work, None).is_err());
        return;
    }
    let root = scratch("no-home");
    for use_override in [false, true] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "missing_home_degrades_and_environment_override_restores_coverage",
            ])
            .env_remove("HOME")
            .env_remove(LEASES_ENV)
            .env(CHILD, root.join("work"));
        if use_override {
            child.env(LEASES_ENV, root.join("leases"));
        }
        assert!(child.status().unwrap().success());
        assert_eq!(root.join("leases/admission").exists(), use_override);
    }
}
