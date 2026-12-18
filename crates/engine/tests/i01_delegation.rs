#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use orbist_domain::{
    plan::{Step, StepState},
    projects::{NavigationTarget, ProjectId},
    tasks::TaskId,
};
use orbist_engine::work::{Unprepared, isolate_copy, prepare_copy};
use orbist_engine::{
    execution,
    work::{self, Outcome, Report, SubmitError, Unusable},
};
use orbist_fleet::Coordinator;
use orbist_policy::{Operation, Permission};
use orbist_protocol::{Capture, Command, NodeKey, PeerIdentity, RequestId};
use orbist_store::Store;
use secrecy::SecretString;
use support::{home, scratch};

const TARGET: NavigationTarget = NavigationTarget::Global;

fn ask(capture: Capture) -> Command {
    Command::Ask {
        request: RequestId("r1".into()),
        target: TARGET,
        capture,
    }
}

#[test]
fn reject_empty_capture() {
    let path = scratch("capture");
    let mut coordinator = home(&path);
    let save = Command::SaveDraft {
        target: TARGET,
        text: "half written".into(),
    };
    work::submit(&mut coordinator, "view", &save).unwrap();
    for (capture, reason) in [
        (Capture::Typed(" \n".into()), Unusable::Empty),
        (Capture::Spoken(String::new()), Unusable::Empty),
        (Capture::Silence, Unusable::Silence),
        (
            Capture::FailedTranscription {
                partial: String::new(),
            },
            Unusable::Transcription,
        ),
    ] {
        assert!(matches!(
            work::submit(&mut coordinator, "view", &ask(capture)),
            Err(SubmitError::Unusable(found)) if found == reason
        ));
        assert_eq!(
            work::draft(&coordinator, TARGET).unwrap().as_deref(),
            Some("half written")
        );
    }
    let partial = Capture::FailedTranscription {
        partial: "fix the".into(),
    };
    work::submit(&mut coordinator, "view", &ask(partial)).unwrap_err();
    drop(coordinator);

    let mut coordinator = home(&path);
    assert_eq!(
        work::draft(&coordinator, TARGET).unwrap().as_deref(),
        Some("fix the")
    );
    assert_eq!(work::tasks(&coordinator, TARGET).unwrap(), []);
    work::submit(
        &mut coordinator,
        "view",
        &ask(Capture::Typed("fix it".into())),
    )
    .unwrap();
    assert_eq!(work::draft(&coordinator, TARGET).unwrap(), None);
    assert_eq!(coordinator.assignments().count(), 0);
}

fn step(name: &str, parents: &[&str]) -> Step {
    Step {
        id: TaskId(name.into()),
        work: format!("run {name}"),
        parents: parents
            .iter()
            .map(|&parent| TaskId(parent.into()))
            .collect(),
        tags: std::collections::BTreeSet::new(),
    }
}

fn finished(name: &str, revision: u64, outcome: Outcome) -> Report {
    Report {
        step: TaskId(name.into()),
        revision,
        outcome,
        outputs: vec![format!("{name}.patch")],
        evidence: vec![format!("{name}.log")],
    }
}

fn reviewed(coordinator: &orbist_fleet::Coordinator) -> Vec<String> {
    work::reviews(coordinator, "crew")
        .unwrap()
        .into_iter()
        .map(|report| report.step.0)
        .collect()
}

#[test]
fn order_reports_for_review() {
    let path = scratch("reports");
    let mut coordinator = home(&path);
    let steps = [step("a", &[]), step("b", &[]), step("c", &["a", "b"])];
    work::open_plan(&mut coordinator, "crew", steps.clone()).unwrap();
    work::report(
        &mut coordinator,
        "crew",
        finished("c", 1, Outcome::Succeeded),
    )
    .unwrap();
    work::report(
        &mut coordinator,
        "crew",
        finished("b", 1, Outcome::Succeeded),
    )
    .unwrap();
    assert_eq!(reviewed(&coordinator), ["b"]);
    drop(coordinator);

    let mut coordinator = home(&path);
    let mut revised = steps.clone();
    revised[0].work = "run a again".into();
    work::revise_plan(&mut coordinator, "crew", revised).unwrap();
    assert!(matches!(
        work::report(
            &mut coordinator,
            "crew",
            finished("a", 1, Outcome::Succeeded)
        ),
        Err(work::CrewError::Outdated)
    ));
    work::report(
        &mut coordinator,
        "crew",
        finished("a", 2, Outcome::Succeeded),
    )
    .unwrap();
    assert_eq!(reviewed(&coordinator), ["b", "a"]);
    work::report(
        &mut coordinator,
        "crew",
        finished("c", 2, Outcome::Succeeded),
    )
    .unwrap();
    assert_eq!(reviewed(&coordinator), ["b", "a", "c"]);
    let handed = work::reviews(&coordinator, "crew").unwrap();
    assert_eq!(handed[2], finished("c", 2, Outcome::Succeeded));
}

#[test]
fn resume_program_step() {
    let path = scratch("program");
    let mut coordinator = home(&path);
    let steps = [
        step("build", &[]),
        step("publish", &["build"]),
        step("announce", &["publish"]),
        step("tidy", &["build"]),
    ];
    work::open_plan(&mut coordinator, "crew", steps).unwrap();
    let mut ran = Vec::new();
    let progress = work::run_plan(&mut coordinator, "crew", |step| {
        ran.push(step.id.0.clone());
        (step.id.0 != "publish").then_some(Outcome::Succeeded)
    })
    .unwrap();
    assert_eq!(progress, work::Progress::Held(TaskId("publish".into())));
    drop(coordinator);

    let mut coordinator = home(&path);
    let mut resumed = Vec::new();
    let mut execute = |step: &Step| {
        resumed.push(step.id.0.clone());
        Some(Outcome::Succeeded)
    };
    assert_eq!(
        work::run_plan(&mut coordinator, "crew", &mut execute).unwrap(),
        work::Progress::Held(TaskId("publish".into()))
    );
    work::resolve_step(
        &mut coordinator,
        "crew",
        &TaskId("publish".into()),
        Outcome::Failed,
    )
    .unwrap();
    assert_eq!(
        work::run_plan(&mut coordinator, "crew", &mut execute).unwrap(),
        work::Progress::Settled
    );
    assert_eq!(ran, ["build", "publish"]);
    assert_eq!(resumed, ["tidy"]);
    let plan = work::plan(&coordinator, "crew").unwrap();
    let state = |name: &str| plan.state(&TaskId(name.into())).unwrap();
    assert_eq!(state("build"), StepState::Succeeded);
    assert_eq!(state("publish"), StepState::Failed);
    assert_eq!(state("announce"), StepState::Blocked);
    assert_eq!(state("tidy"), StepState::Succeeded);
}

#[test]
fn steering_mail_is_taken_once_and_in_order() {
    let path = support::scratch("steering");
    let mut journal = orbist_store::Store::open(&path.join("orbist.redb")).unwrap();
    let task = orbist_domain::tasks::TaskId("t".to_owned());
    let mail = |sequence, generation, text: &str| orbist_protocol::Steering {
        task: task.clone(),
        sequence,
        generation,
        text: text.to_owned(),
    };
    let mut take = |mail| orbist_engine::work::receive(&mut journal, &mail).unwrap();

    assert_eq!(take(mail(2, 0, "early")), 0);
    assert_eq!(take(mail(1, 0, "one")), 1);
    assert_eq!(take(mail(1, 0, "one")), 1);
    assert_eq!(take(mail(2, 0, "two")), 2);
    assert_eq!(take(mail(5, 1, "after switch")), 5);
    assert_eq!(
        orbist_engine::work::inbox(&journal, &task).unwrap(),
        ["one", "two", "after switch"]
    );
}

#[test]
fn warm_attach_requires_the_checkpointed_identity() {
    let path = support::scratch("turns");
    let mut journal = orbist_store::Store::open(&path.join("orbist.redb")).unwrap();
    let task = orbist_domain::tasks::TaskId("t".to_owned());
    let bound = work::Binding {
        nonce: "n1".into(),
        account: "personal".into(),
        session: "s1".into(),
        workspace: "/work/alpha".into(),
        generation: 1,
    };
    let gap = |reason: &str| work::Attached::Gap(vec![reason.into(), "reconstruct".into()]);
    assert_eq!(
        work::attach(&journal, &task, &bound).unwrap(),
        gap("no checkpoint")
    );
    work::checkpoint_turn(&mut journal, &task, &bound, "draft").unwrap();
    assert_eq!(
        work::attach(&journal, &task, &bound).unwrap(),
        work::Attached::Warm(vec!["draft".into()])
    );
    for changed in [
        work::Binding {
            nonce: "n2".into(),
            ..bound.clone()
        },
        work::Binding {
            account: "work".into(),
            ..bound.clone()
        },
        work::Binding {
            session: "s2".into(),
            ..bound.clone()
        },
        work::Binding {
            workspace: "/work/beta".into(),
            ..bound.clone()
        },
        work::Binding {
            generation: 2,
            ..bound.clone()
        },
    ] {
        assert_eq!(
            work::attach(&journal, &task, &changed).unwrap(),
            gap("identity mismatch")
        );
    }
    assert!(!work::turn_completed(&journal, &task).unwrap());
    work::expire_session(&mut journal, &task).unwrap();
    assert_eq!(
        work::attach(&journal, &task, &bound).unwrap(),
        gap("session expired")
    );
    work::finish_turn(&mut journal, &task).unwrap();
    assert!(work::turn_completed(&journal, &task).unwrap());
}

#[test]
fn teach_and_recall() {
    let path = scratch("teach");
    let mut home = home(&path);
    let (alpha, beta) = (ProjectId(1), ProjectId(2));
    work::teach(&mut home, alpha, "index before search").unwrap();
    work::save_runbook(&mut home, alpha, "release", "tag then publish").unwrap();

    assert_eq!(
        work::applicable(&home, alpha).unwrap(),
        ["index before search", "release: tag then publish"]
    );
    assert_eq!(work::applicable(&home, beta).unwrap(), Vec::<String>::new());

    work::copy_runbook(&mut home, alpha, "release", beta).unwrap();
    work::enable_runbook(&mut home, alpha, "release", false).unwrap();
    assert_eq!(
        work::applicable(&home, alpha).unwrap(),
        ["index before search"]
    );
    assert_eq!(
        work::applicable(&home, beta).unwrap(),
        ["release: tag then publish"]
    );
    assert!(matches!(
        work::copy_runbook(&mut home, alpha, "absent", beta),
        Err(work::MemoryError::Unknown)
    ));
}

#[test]
fn a_spent_hold_is_released_only_by_an_enrolled_sender() {
    let path = scratch("spent");
    let mut home = home(&path);
    let task = TaskId("t".into());
    let stranger = PeerIdentity {
        node_key: NodeKey("node-stranger".into()),
        ..home.identity().clone()
    };
    let owner = home.identity().clone();
    work::hold_spent(&mut home, &task).unwrap();

    let worker = owner.node_key.clone();
    assert!(matches!(
        work::answer_spent(&mut home, &stranger, &task, "continue", &worker),
        Err(work::SpentError::Sender(_))
    ));
    assert_eq!(
        work::answer_spent(&mut home, &owner, &task, "wait", &worker).unwrap(),
        None
    );
    assert_eq!(work::spent_decisions(&home).unwrap(), Vec::<String>::new());
}

struct Broken(u32);

fn command_operation(
    journal: &mut Store,
    home: &Coordinator,
    effect: &str,
    command: &str,
) -> Operation {
    execution::permit(journal, "shell.run", Permission::Allow).unwrap();
    Operation {
        actor: "worker".into(),
        project: "global".into(),
        task: "t".into(),
        attempt: "1".into(),
        step: effect.into(),
        pin: home.identity().node_key.0.clone(),
        selection: "local".into(),
        action: "shell.run".into(),
        command_revision: 1,
        inputs: std::collections::BTreeMap::from([("command".to_owned(), command.to_owned())]),
        data_version: "1".into(),
        scope: effect.into(),
        destination: "local".into(),
        policy_revision: execution::policy_revision(journal, "shell.run").unwrap(),
        config_revision: 1,
        secrets: std::collections::BTreeMap::new(),
    }
}

impl work::Shell for Broken {
    fn run(&mut self, _command: &str, _: work::CommandLimits) -> work::Ran {
        self.0 += 1;
        work::Ran {
            succeeded: false,
            output: "denied for sk-canary-1".into(),
        }
    }
}

#[test]
fn task_command_limits() {
    let path = scratch("limits");
    let mut home = home(&path);
    let mut journal = Store::open(&scratch("limits-journal").join("journal.redb")).unwrap();
    let task = TaskId("t".into());
    let scrubber =
        execution::Scrubber::new([SecretString::from("sk-canary-1".to_owned())]).unwrap();
    let mut shell = Broken(0);
    let peer = home.identity().clone();
    let mut step = 0;
    let mut run = |home: &mut Coordinator, command: &str, shell: &mut Broken| {
        step += 1;
        let effect = format!("step-{step}");
        let operation = command_operation(&mut journal, home, &effect, command);
        let request = execution::Request {
            effect: &effect,
            operation: &operation,
            peer: &peer,
            now: 0,
        };
        work::run_command(home, &mut journal, &scrubber, shell, &request)
    };

    assert!(matches!(
        run(&mut home, "curl", &mut shell),
        Err(work::ToolError::Stopped(work::Stop::Ungranted))
    ));
    work::allow_commands(&mut home, &task, 2).unwrap();
    for _ in 0..2 {
        run(&mut home, "curl sk-canary-1", &mut shell).unwrap();
    }
    for command in ["curl sk-canary-1", "ls"] {
        assert!(matches!(
            run(&mut home, command, &mut shell),
            Err(work::ToolError::Stopped(work::Stop::Repeated))
        ));
    }
    assert_eq!(shell.0, 2);

    work::allow_commands(&mut home, &task, 2).unwrap();
    run(&mut home, "ls", &mut shell).unwrap();
    work::withdraw_commands(&mut home, &task).unwrap();
    assert!(matches!(
        run(&mut home, "ls", &mut shell),
        Err(work::ToolError::Stopped(work::Stop::Withdrawn))
    ));
    assert_eq!(shell.0, 3);

    let record = work::command_record(&home, &task).unwrap();
    assert_eq!(record.stopped, Some(work::Stop::Withdrawn));
    assert_eq!(record.outputs.len(), 3);
    assert!(!format!("{record:?}").contains("canary"));
}

fn git_in(directory: &std::path::Path, arguments: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(directory)
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(arguments)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn copies_keep_both_edits_and_recover_a_failed_preparation() {
    let root = scratch("copies");
    let repository = root.join("repository");
    std::fs::create_dir_all(&repository).unwrap();
    git_in(&repository, &["init", "-q"]);
    git_in(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "base"],
    );
    let copies = root.join("copies");
    std::fs::create_dir_all(&copies).unwrap();
    let (first, second) = (TaskId("a".into()), TaskId("b".into()));
    let left = isolate_copy(&repository, &copies, &first).unwrap();
    std::fs::write(left.join("main.rs"), "first").unwrap();

    std::fs::write(copies.join("b"), "occupied").unwrap();
    let mut home = home(&scratch("copies-home"));
    let failed = isolate_copy(&repository, &copies, &second);
    assert_eq!(failed, Err(Unprepared::Failed));
    assert_eq!(prepare_copy(&mut home, &second, failed).unwrap(), None);

    std::fs::remove_file(copies.join("b")).unwrap();
    let retried = isolate_copy(&repository, &copies, &second);
    let right = prepare_copy(&mut home, &second, retried).unwrap().unwrap();
    std::fs::write(right.join("main.rs"), "second").unwrap();
    assert_eq!(isolate_copy(&repository, &copies, &first), Ok(left.clone()));
    assert_eq!(
        std::fs::read_to_string(left.join("main.rs")).unwrap(),
        "first"
    );
    assert_eq!(
        std::fs::read_to_string(right.join("main.rs")).unwrap(),
        "second"
    );
    assert_eq!(
        isolate_copy(&repository, &copies, &TaskId("../escape".into())),
        Err(Unprepared::Failed)
    );
}

#[test]
fn only_finished_unpinned_idle_copies_are_swept() {
    let root = scratch("sweep");
    let repository = root.join("repository");
    std::fs::create_dir_all(&repository).unwrap();
    git_in(&repository, &["init", "-q", "-b", "main"]);
    git_in(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "base"],
    );
    let copies = root.join("copies");
    std::fs::create_dir_all(&copies).unwrap();
    let mut home = home(&scratch("sweep-home"));
    let names = ["open", "old", "recent", "pinned"];
    for name in names {
        isolate_copy(&repository, &copies, &TaskId(name.into())).unwrap();
    }
    work::close_task(&mut home, &TaskId("old".into()), 10).unwrap();
    work::close_task(&mut home, &TaskId("recent".into()), 500).unwrap();
    work::close_task(&mut home, &TaskId("pinned".into()), 10).unwrap();
    work::pin_task(&mut home, &TaskId("pinned".into())).unwrap();
    let swept = work::sweep_copies(&home, &copies, 100).unwrap();
    let outcome = |name: &str| swept.iter().find(|s| s.task == name).unwrap().removed;
    assert_eq!(outcome("old"), Ok(()));
    assert_eq!(outcome("open"), Err(work::Kept::NotFinished));
    assert_eq!(outcome("recent"), Err(work::Kept::TooRecent));
    assert_eq!(outcome("pinned"), Err(work::Kept::Pinned));
    assert!(!copies.join("old").exists());
    for name in ["open", "recent", "pinned"] {
        assert!(copies.join(name).exists(), "{name}");
    }
    work::mark_delivered(&mut home, &TaskId("open".into()), 20).unwrap();
    let again = work::sweep_copies(&home, &copies, 100).unwrap();
    assert_eq!(
        again.iter().find(|s| s.task == "open").unwrap().removed,
        Ok(())
    );
}
