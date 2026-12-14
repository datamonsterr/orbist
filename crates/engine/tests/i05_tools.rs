#![allow(clippy::unwrap_used)]

mod support;

use orbist_domain::tasks::TaskId;
use orbist_engine::{
    execution::{Hook, Scrubber},
    work::{self, Load, LoadProbe, LocalShell, Platform},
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

struct Probe;

impl LoadProbe for Probe {
    fn sample(&mut self) -> Load {
        Load {
            cpu_percent: 90,
            ram_mib: 2048,
        }
    }
}

#[derive(Default)]
struct Gatekeeper {
    veto: bool,
    after: u32,
}

impl Hook for Gatekeeper {
    fn before(&mut self, _operation: &str) -> Result<(), String> {
        if self.veto {
            Err("busy sk-canary-7".into())
        } else {
            Ok(())
        }
    }

    fn after(&mut self, _operation: &str, _result: &str) -> Result<(), String> {
        self.after += 1;
        Err("notify sk-canary-7".into())
    }
}

#[test]
fn report_heavy_tasks() {
    let folder = scratch("heavy");
    let scrubber = Scrubber::new([SecretString::from("sk-canary-7".to_owned())]).unwrap();
    let mut shell = LocalShell { directory: &folder };
    let mut hooks = Gatekeeper::default();

    let report = work::run_heavy(&mut hooks, &mut Probe, &scrubber, &mut shell, "echo built");
    assert!(report.ran.as_ref().unwrap().succeeded);
    assert_eq!(report.load.cpu_percent, 90);
    assert_eq!(report.hook_failure.as_deref(), Some("notify [masked]"));
    assert_eq!(hooks.after, 1);

    hooks.veto = true;
    let vetoed = work::run_heavy(&mut hooks, &mut Probe, &scrubber, &mut shell, "echo built");
    assert_eq!(vetoed.ran, None);
    assert_eq!(vetoed.hook_failure.as_deref(), Some("busy [masked]"));
    assert_eq!(hooks.after, 1);

    for platform in [Platform::MacOs, Platform::Linux, Platform::Windows] {
        for authorized in [false, true] {
            let offered = work::service_actions(platform, authorized);
            let expected = platform == Platform::MacOs && authorized;
            assert_eq!(!offered.is_empty(), expected, "{platform:?} {authorized}");
        }
    }
}
