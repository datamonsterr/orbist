#![allow(clippy::unwrap_used)]

use orbist_engine::execution::{Judge, judge};
use orbist_store::Store;

#[derive(Default)]
struct Stub {
    calls: u32,
}

impl Judge for Stub {
    fn choose(&mut self, _subject: &str, choices: &[&str]) -> Option<String> {
        self.calls += 1;
        choices.last().map(|choice| (*choice).to_owned())
    }
}

#[test]
fn judgments_survive_restart_until_the_task_or_policy_changes() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("orbist.redb");
    let mut small = Stub::default();
    let tied = ["left", "right"];
    let mut ask = |subject: &str, policy: u64| {
        let mut journal = Store::open(&path).unwrap();
        let chosen = judge(&mut journal, &mut small, subject, policy, &tied).unwrap();
        (chosen, small.calls)
    };
    assert_eq!(ask("fix the build", 1), (Some("right"), 1));
    assert_eq!(ask("fix the build", 1), (Some("right"), 1));
    assert_eq!(ask("fix the docs", 1), (Some("right"), 2));
    assert_eq!(ask("fix the build", 2), (Some("right"), 3));
}
