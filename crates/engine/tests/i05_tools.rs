#![allow(clippy::unwrap_used)]

mod support;

use orbist_domain::tasks::TaskId;
use orbist_engine::{
    execution::Scrubber,
    work::{self, LocalShell},
};
use secrecy::SecretString;
use support::{home, scratch};

#[test]
fn run_task_tools() {
    let mut home = home(&scratch("tools-home"));
    let folder = scratch("tools");
    let scrubber = Scrubber::new([SecretString::from("unused-secret".to_owned())]).unwrap();
    let (first, second) = (TaskId("a".into()), TaskId("b".into()));
    let mut shell = LocalShell { directory: &folder };
    for task in [&first, &second] {
        work::allow_commands(&mut home, task, 2).unwrap();
    }

    for (task, command) in [(&first, "echo one> made"), (&second, "echo two")] {
        assert!(
            work::run_command(&mut home, &scrubber, &mut shell, task, command)
                .unwrap()
                .succeeded
        );
    }
    for _ in 0..2 {
        let ran = work::run_command(&mut home, &scrubber, &mut shell, &first, "exit 3").unwrap();
        assert!(!ran.succeeded);
    }
    assert!(work::run_command(&mut home, &scrubber, &mut shell, &first, "exit 3").is_err());

    assert!(folder.join("made").exists());
    let outputs = |task| work::command_record(&home, task).unwrap().outputs;
    assert_eq!(outputs(&first).len(), 3);
    assert_eq!(outputs(&second).len(), 1);
    assert!(outputs(&second)[0].contains("two"));
}
