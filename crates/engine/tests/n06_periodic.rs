#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use orbist_domain::tasks::AttemptId;
use orbist_engine::desktop::{self, Journal, Run, RunState};
use orbist_fleet::{Checkpoint, Coordinator, RECOVERY_TARGET, restore};

const START: u64 = 1_900_000_000_000;

struct World {
    home: Coordinator,
    run: Run,
}

impl World {
    fn new(name: &str) -> Self {
        let directory = support::scratch(&format!("periodic-{name}"));
        let home = support::home(&support::scratch(&format!("periodic-{name}-home")));
        let run = Run {
            task: "t1".to_owned(),
            state: RunState::Working,
            detail: String::new(),
            account: String::new(),
            provider: String::new(),
            directory,
            started: START,
            ended: 0,
        };
        Self { home, run }
    }

    fn edit(&self, name: &str, contents: &str, at: u64) {
        let path = self.run.directory.join(name);
        fs::write(&path, contents).unwrap();
        stamp(&path, at);
    }

    fn capture(&mut self, now: u64) -> bool {
        desktop::capture_run(&mut self.home, &self.run, now).unwrap()
    }

    fn view(&mut self, now: u64) -> desktop::RecoveryView {
        desktop::recovery_view(&mut self.home, &self.run, now).unwrap()
    }

    fn restored(&mut self) -> PathBuf {
        let saved = Checkpoint::latest(&Journal(&mut self.home), &AttemptId("t1".to_owned()))
            .unwrap()
            .unwrap();
        let target = support::scratch(&format!("periodic-restore-{}", saved.captured_at));
        restore(&Journal(&mut self.home), &saved, &target).unwrap();
        target
    }
}

fn stamp(path: &Path, at: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(at))
        .unwrap();
}

#[test]
fn an_unchanged_run_is_not_captured_again() {
    let mut world = World::new("unchanged");
    world.edit("a.txt", "one", START);
    assert!(world.capture(START + 1));
    assert!(!world.capture(START + 2));
    world.edit("a.txt", "two", START + 3);
    assert!(world.capture(START + 4));
    assert_eq!(
        fs::read_to_string(world.restored().join("a.txt")).unwrap(),
        "two"
    );
}

#[test]
fn a_new_run_shows_no_copy_and_every_file_unsent() {
    let mut world = World::new("new");
    world.edit("a.txt", "one", START);
    let view = world.view(START + 4_000);
    assert_eq!(view.confirmed_at, None);
    assert_eq!(view.unsent, ["a.txt"]);
    assert_eq!(view.behind_ms, 4_000);
    assert_eq!(view.lag_ms, None);
    assert!(view.missing.contains(&"a confirmed copy".to_owned()));
    assert!(view.missing.contains(&"a provider session".to_owned()));
}

#[test]
fn lag_is_measured_from_the_oldest_unsent_edit() {
    let mut world = World::new("lag");
    world.edit("a.txt", "one", START);
    world.edit("b.txt", "one", START);
    world.capture(START + 1_000);
    world.edit("a.txt", "two", START + 2_000);
    world.edit("b.txt", "two", START + 5_000);
    let behind = world.view(START + 6_000);
    assert_eq!(behind.confirmed_at, Some(START + 1_000));
    assert_eq!(behind.unsent, ["a.txt", "b.txt"]);
    assert_eq!(behind.behind_ms, 4_000);
    assert!(!behind.late());
    world.capture(START + 7_000);
    let caught = world.view(START + 8_000);
    assert_eq!(caught.unsent, Vec::<String>::new());
    assert_eq!(caught.behind_ms, 0);
    assert_eq!(caught.lag_ms, Some(5_000));
    assert_eq!(caught.worst_ms, 5_000);
    assert_eq!(caught.misses, 0);
}

#[test]
fn a_missed_target_is_counted_and_an_unsent_edit_is_late() {
    let mut world = World::new("missed");
    world.edit("a.txt", "one", START);
    world.capture(START + 1);
    let target = u64::try_from(RECOVERY_TARGET.as_millis()).unwrap();
    world.edit("a.txt", "two", START + 1_000);
    assert!(world.view(START + 1_001 + target).late());
    world.capture(START + 1_001 + target);
    world.edit("a.txt", "three", START + 20_000);
    world.capture(START + 21_000);
    let view = world.view(START + 22_000);
    assert_eq!(view.misses, 1);
    assert_eq!(view.lag_ms, Some(1_000));
    assert_eq!(view.worst_ms, target + 1);
    world.edit("a.txt", "four", START + 22_000);
    let summary = desktop::recovery_summary(&mut world.home, &world.run, START + 24_000).unwrap();
    assert_eq!(summary.confirmed_at, Some(START + 21_000));
    assert_eq!(summary.behind_ms, 2_000);
    assert_eq!(summary.lag_ms, view.lag_ms);
    assert_eq!(summary.misses, u64::from(view.misses));
    assert_eq!(summary.restored_from, None);
}

#[test]
fn a_deleted_file_is_unsent_until_captured() {
    let mut world = World::new("deleted");
    world.edit("a.txt", "one", START);
    world.edit("b.txt", "one", START);
    world.capture(START + 1);
    fs::remove_file(world.run.directory.join("b.txt")).unwrap();
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    assert_eq!(world.view(now).unsent, ["b.txt"]);
    assert!(world.capture(now));
    assert!(!world.restored().join("b.txt").exists());
}

#[test]
fn a_commit_after_the_copy_is_unsent() {
    let mut world = World::new("commit");
    let git = |directory: &Path, arguments: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(directory)
            .args(["-c", "user.name=test", "-c", "user.email=test@example.test"])
            .args(arguments)
            .status()
            .unwrap();
        assert!(status.success(), "git {arguments:?}");
    };
    git(&world.run.directory, &["init", "--quiet"]);
    world.edit("a.txt", "one", START);
    git(&world.run.directory, &["add", "a.txt"]);
    git(&world.run.directory, &["commit", "--quiet", "-m", "one"]);
    assert!(world.capture(START + 1));
    assert!(!world.capture(START + 2));
    world.edit("a.txt", "two", START + 3);
    git(&world.run.directory, &["commit", "--quiet", "-am", "two"]);
    assert_ne!(world.view(START + 4).unsent, Vec::<String>::new());
    assert!(world.capture(START + 5));
    assert_eq!(
        fs::read_to_string(world.restored().join("a.txt")).unwrap(),
        "two"
    );
}
