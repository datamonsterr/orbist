#![allow(clippy::expect_used)]
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::TestAppContext;

use common::served::Served;
use orbist_desktop::card::Chip;
use orbist_desktop::live::{Home, LiveWorkspace};
use orbist_desktop::model::{CrewState, Crewmate, Provider, Workspace};
use orbist_desktop::session::Stage;
use orbist_engine::desktop;
use orbist_engine::execution::{
    Authentication, Harness, Host, Method, Probe, Programs, Scrubber, Toolset, agent_session,
    connect, set_toolset,
};

struct SignedIn;

impl Host for SignedIn {
    fn probe(&mut self, _harness: Harness) -> Option<Probe> {
        Some(Probe {
            version: "2".into(),
            methods: vec![Method::Subscription],
        })
    }

    fn authenticate(&mut self, _harness: Harness, _method: Method) -> Authentication {
        Authentication::Identity("team".into())
    }
}

const ANSWERS: &str = r#"
read line
echo "worked" >> notes.txt
case "$CLAUDE_CONFIG_DIR" in */logins/*) home="${CLAUDE_CONFIG_DIR##*/}" ;; *) home=system ;; esac
printf '{"type":"result","is_error":false,"session_id":"s1","result":"done from [%s]"}\n' "$home"
"#;
const DIES: &str = "read line\nexit 1\n";
const HANGS: &str = "read line\nwhile read -r _; do :; done\n";

fn agent(folder: &Path, body: &str) {
    let bin = folder.join("bin");
    fs::create_dir_all(&bin).expect("a bin folder");
    let program = bin.join("claude");
    fs::write(
        &program,
        format!("#!/bin/sh\n[ \"$1\" = --version ] && echo 9.9 && exit 0\n[ \"$*\" = 'auth status --json' ] && echo '{{\"loggedIn\":true}}' && exit 0\n{body}"),
    )
    .expect("a fake agent");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
}

fn open(folder: &Path) -> Served {
    let path = format!("{}:/usr/bin:/bin", folder.join("bin").display());
    Served::new(folder, Programs::confined(path, folder))
}

fn crew(workspace: &LiveWorkspace) -> Crewmate {
    workspace.first_mates()[0].crew[0].clone()
}

fn settled(home: &Rc<Home>) -> LiveWorkspace {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        home.settle();
        let workspace = LiveWorkspace::new(Rc::clone(home));
        workspace.pump();
        let workspace = LiveWorkspace::new(Rc::clone(home));
        if matches!(
            crew(&workspace).state,
            CrewState::Landed | CrewState::Failed
        ) {
            return workspace;
        }
        assert!(Instant::now() < deadline, "{:?}", crew(&workspace));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_ask_launches_the_native_agent_and_shows_what_it_did() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    let workspace = LiveWorkspace::new(Rc::clone(&home));

    assert!(workspace.ask("global", "write the notes"));
    home.settle();
    let started = LiveWorkspace::new(Rc::clone(&home));
    assert!(matches!(
        crew(&started).state,
        CrewState::Working | CrewState::Landed
    ));
    assert_eq!(crew(&started).provider, Provider::Claude);

    let landed = settled(&home);
    assert_eq!(crew(&landed).state, CrewState::Landed);
    assert_eq!(crew(&landed).note, "done from [system]");
    assert!(
        landed
            .deck("global")
            .iter()
            .any(|card| card.lead.contains("Awaiting review"))
    );
    assert_eq!(landed.tool_budget("t1"), Some((9, 9, false)));
    let copy = folder.path().join("home/copies/t1/notes.txt");
    assert_eq!(
        fs::read_to_string(copy).expect("the agent wrote here"),
        "worked\n"
    );
}

#[gpui::test]
fn the_record_of_a_launched_task_shows_its_tool_budget(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write the notes"));
    home.settle();
    let landed = settled(&home);
    common::assert_seen(record(cx, landed), &["Tools: 9 of 9"]);
}

fn record(cx: &mut TestAppContext, workspace: LiveWorkspace) -> &mut gpui::VisualTestContext {
    let (shell, cx) = common::open_with(cx, Rc::new(workspace));
    common::press(cx, "enter");
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(Stage::Record("t1".to_owned()), window, cx);
        });
    });
    cx.run_until_parked();
    cx
}

const CAPTURE: u64 = 1_900_000_000_000;

fn captured(home: &Rc<Home>, restarted: bool) -> LiveWorkspace {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        home.settle();
        let workspace = LiveWorkspace::new(Rc::clone(home));
        if workspace.recovery("t1").is_some_and(|record| {
            if restarted {
                record.restored_from.is_some()
            } else {
                record.confirmed_at == Some(CAPTURE)
            }
        }) {
            return workspace;
        }
        assert!(
            Instant::now() < deadline,
            "missing recovery: {:?}",
            workspace.recovery("t1")
        );
    }
}

fn checkpoint(folder: &Path, lag: u64) -> Served {
    agent(folder, STALLS);
    let home = open(folder);
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write the notes"));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        home.settle();
        if agent_session(&desktop::Journal(&mut home.coordinator()), "t1")
            .expect("session")
            .is_some_and(|session| session.confirmed.is_some())
        {
            break;
        }
        assert!(Instant::now() < deadline, "missing session");
    }
    home.seed(move |home| {
        let run = desktop::runs(home).expect("runs").remove(0);
        desktop::capture_run(home, &run, CAPTURE - lag).expect("baseline");
        let path = run.directory.join("notes.txt");
        fs::write(&path, "checkpoint").expect("edit");
        fs::File::open(path)
            .expect("notes")
            .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(CAPTURE - lag))
            .expect("timestamp");
        assert!(desktop::capture_run(home, &run, CAPTURE).expect("capture"));
    });
    home
}

#[gpui::test]
fn live_checkpoint(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("folder");
    let home = checkpoint(folder.path(), 500);
    let cx = record(cx, captured(&home, false));
    common::assert_seen(
        cx,
        &[
            "Last checkpoint: 2030-03-17 17:46:40Z",
            "Capture lag: 500 ms",
            "Missed targets: 0",
        ],
    );
}

#[gpui::test]
fn late_checkpoint(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("folder");
    let home = checkpoint(folder.path(), 12_000);
    let cx = record(cx, captured(&home, false));
    common::assert_seen(cx, &["Capture lag: 12 s", "Missed targets: 1"]);
}

#[gpui::test]
fn restored_checkpoint(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("folder");
    drop(checkpoint(folder.path(), 500));
    let home = open(folder.path());
    let cx = record(cx, captured(&home, true));
    common::assert_seen(cx, &["Restored from: 2030-03-17 17:46:40Z"]);
}

#[test]
fn an_agent_over_its_tool_budget_is_held_and_says_by_how_much() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    let tools = ["task_create", "task_status"].map(str::to_owned).to_vec();
    home.seed(move |engine| {
        set_toolset(
            &mut desktop::Journal(engine),
            "t1",
            &Toolset { tools, limit: 1 },
        )
    })
    .expect("a toolset");
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write the notes"));
    home.settle();
    let held = settled(&home);
    assert_eq!(crew(&held).state, CrewState::Failed);
    assert_eq!(held.tool_budget("t1"), Some((2, 1, true)));
}

#[test]
fn a_managed_login_runs_in_its_own_home_and_pinning_the_system_login_does_not() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    home.seed(|engine| {
        let scrubber = Scrubber::new(Vec::new()).expect("a scrubber");
        connect(
            &mut desktop::Journal(engine),
            &mut SignedIn,
            &scrubber,
            Harness::Claude,
            Method::Subscription,
        )
        .map(drop)
    })
    .expect("a sign-in");
    home.seed(|engine| {
        use orbist_engine::execution::{Reading, apply_reading};
        let now = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_millis(),
        )
        .expect("timestamp");
        apply_reading(
            &mut desktop::Journal(engine),
            "team",
            Ok(Some(Reading {
                window: 1,
                remaining: 50,
                limit: Some(100),
                resets_at: None,
                window_ms: None,
                percentage: false,
            })),
            now,
        )
    })
    .expect("fresh managed quota");
    let workspace = LiveWorkspace::new(Rc::clone(&home));
    assert_eq!(workspace.login_mode("global"), "Auto");

    assert!(workspace.ask("global", "first"));
    home.settle();
    assert_eq!(crew(&settled(&home)).note, "done from [team]");

    workspace
        .choose_login("global", "Pinned:system-claude")
        .expect("the system login");
    home.settle();
    assert_eq!(workspace.login_mode("global"), "Pinned:system-claude");
    assert!(workspace.ask("global", "second"));
    home.settle();
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        home.settle();
        workspace.pump();
        let next = LiveWorkspace::new(Rc::clone(&home));
        let second = next.first_mates()[0].crew[1].clone();
        if second.state == CrewState::Landed {
            assert_eq!(second.note, "done from [system]");
            break;
        }
        assert!(Instant::now() < deadline, "{second:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_failed_run_asks_for_attention_and_retry_launches_again() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), DIES);
    let home = open(folder.path());
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write the notes"));
    home.settle();
    let failed = settled(&home);
    assert_eq!(crew(&failed).state, CrewState::Failed);
    let card = failed.deck("global").remove(0);
    for label in ["Model", "Account", "Skipped", "Allowance", "Waiting"] {
        assert!(
            card.facts
                .iter()
                .any(|fact| fact.label == label && !fact.value.is_empty()),
            "{label}"
        );
    }

    agent(folder.path(), ANSWERS);
    failed.decide(&card, "Retry", false).expect("retried");
    home.settle();
    assert_eq!(crew(&settled(&home)).state, CrewState::Landed);
}

#[test]
fn answer_then_review_checkpoint_on_fourth_interruption() {
    let folder = tempfile::tempdir().expect("folder");
    let home = checkpoint(folder.path(), 500);
    home.seed(|home| orbist_engine::work::block(home, "t1", "Which branch?").expect("question"));
    drop(home);

    let home = open(folder.path());
    let waiting = LiveWorkspace::new(Rc::clone(&home));
    let question = waiting.deck("global").remove(0);
    assert_eq!(question.chip, Chip::Decision);
    waiting.decide(&question, "main", true).expect("answer");
    drop(waiting);
    let recoveries = |home: &Served| {
        home.seed(|home| {
            orbist_engine::execution::attempts(&desktop::Journal(home)).expect("attempts")[0]
                .consecutive_recoveries
        })
    };
    home.settle();
    assert_eq!(recoveries(&home), 0);
    drop(home);
    for count in 1..=3 {
        let home = open(folder.path());
        pumped(&home, |workspace| {
            (crew(workspace).state == CrewState::Working).then_some(())
        });
        assert_eq!(recoveries(&home), count);
    }

    let home = open(folder.path());
    let failed = settled(&home);
    let cards = failed.deck("global");
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(card.chip, Chip::Attention);
    assert!(card.lead.contains("3 automatic recoveries"));
    let at = failed
        .recovery("t1")
        .expect("record")
        .confirmed_at
        .expect("checkpoint");
    let time = jiff::Timestamp::from_millisecond(i64::try_from(at).expect("millis")).expect("time");
    assert!(card.lead.contains(&time.to_string()));
    assert_eq!(card.actions[0].label, "Retry");
    agent(folder.path(), ANSWERS);
    failed.decide(card, "Retry", false).expect("retry");
    home.settle();
    assert_eq!(crew(&settled(&home)).state, CrewState::Landed);
    assert_eq!(recoveries(&home), 0);
}

#[test]
fn a_run_cut_off_by_a_restart_resumes() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), HANGS);
    let home = open(folder.path());
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write the notes"));
    home.settle();
    assert_eq!(
        crew(&LiveWorkspace::new(Rc::clone(&home))).state,
        CrewState::Working
    );
    drop(home);

    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    assert_eq!(crew(&settled(&home)).state, CrewState::Landed);
}

const ASKS: &str = r#"
read line
echo '{"type":"system","subtype":"init","session_id":"s1"}'
echo '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo publish"}}}'
read answer
echo "$answer" >> "${0%/*}/answers"
echo '{"type":"result","is_error":false,"session_id":"s1","result":"finished","usage":{"input_tokens":1200,"output_tokens":34}}'
"#;

const STALLS: &str = r#"
read line
echo '{"type":"system","subtype":"init","session_id":"s1"}'
while read -r _; do :; done
"#;

const RECORDS: &str = r#"
read line
echo "$@" > "${0%/*}/arguments"
echo "$line" > "${0%/*}/asked"
echo '{"type":"result","is_error":false,"session_id":"s1","result":"finished"}'
"#;

fn pumped<T>(home: &Rc<Home>, mut ready: impl FnMut(&LiveWorkspace) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        home.settle();
        LiveWorkspace::new(Rc::clone(home)).pump();
        if let Some(found) = ready(&LiveWorkspace::new(Rc::clone(home))) {
            return found;
        }
        assert!(Instant::now() < deadline, "the run never got there");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_permission_request_waits_on_a_card_and_the_answer_reaches_the_agent() {
    for (choice, behavior) in [("Allow once", "allow"), ("Deny", "deny")] {
        let folder = tempfile::tempdir().expect("a temporary folder");
        agent(folder.path(), ASKS);
        let home = open(folder.path());
        assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "publish"));
        home.settle();

        let (workspace, card) = pumped(&home, |workspace| {
            let card = workspace
                .deck("global")
                .into_iter()
                .find(|card| card.chip == Chip::RequiredAction)?;
            Some((LiveWorkspace::new(Rc::clone(&home)), card))
        });
        assert_eq!(card.lead, "Claude wants to run `cargo publish`");
        assert!(
            !card
                .actions
                .iter()
                .any(|a| a.label == "Always for this project")
        );
        assert_eq!(crew(&workspace).state, CrewState::Asking);
        workspace
            .decide(&card, choice, false)
            .expect("the answer is taken");
        home.settle();

        let landed = settled(&home);
        assert!(
            landed
                .deck("global")
                .iter()
                .all(|card| card.chip != Chip::RequiredAction)
        );
        let sent = fs::read_to_string(folder.path().join("bin/answers")).expect("an answer");
        assert!(
            sent.contains(&format!("\"behavior\":\"{behavior}\"")),
            "{sent}"
        );
    }
}

#[test]
fn a_restart_resumes_the_provider_session_without_repeating_the_prompt() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), STALLS);
    let home = open(folder.path());
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write the notes"));
    home.settle();
    pumped(&home, |_| {
        let mut coordinator = home.coordinator();
        agent_session(&desktop::Journal(&mut coordinator), "t1")
            .ok()
            .flatten()?
            .confirmed
    });
    drop(home);

    agent(folder.path(), RECORDS);
    let home = open(folder.path());
    let landed = crew(&settled(&home));
    assert_eq!(landed.state, CrewState::Landed, "{landed:?}");
    let arguments = fs::read_to_string(folder.path().join("bin/arguments")).expect("arguments");
    assert!(arguments.contains("--resume s1"), "{arguments}");
    let asked = fs::read_to_string(folder.path().join("bin/asked")).expect("a prompt");
    assert!(!asked.contains("write the notes"), "{asked}");
    assert!(asked.contains("where you stopped"), "{asked}");
}

#[test]
fn tokens_from_a_turn_reach_the_usage_record() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(
        folder.path(),
        "read line\necho '{\"type\":\"result\",\"is_error\":false,\"session_id\":\"s\",\"result\":\"ok\",\"usage\":{\"input_tokens\":1200,\"output_tokens\":34}}'\n",
    );
    let home = open(folder.path());
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "count"));
    home.settle();
    settled(&home);
    let coordinator = home.coordinator();
    let turns = desktop::turns(&coordinator, "t1").expect("turns");
    assert_eq!(turns.iter().map(|turn| turn.tokens).sum::<u64>(), 1234);
}

#[gpui::test]
fn a_system_login_with_no_known_quota_still_has_a_meter_and_menu(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    let workspace = LiveWorkspace::new(Rc::clone(&home));
    let (_shell, cx) = common::open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(&home))));
    common::press(cx, "enter");

    common::click(cx, "Claude quota unknown");
    common::assert_seen(cx, &["Auto", "Use the system login"]);
    common::click(cx, "Use the system login");
    home.settle();
    assert_eq!(workspace.login_mode("global"), "Pinned:system-claude");
}

fn seed_diamond_plan(served: &Served) -> (String, String, String, String) {
    use orbist_domain::{plan::Step, projects::NavigationTarget};
    use orbist_engine::work;
    use orbist_protocol::{Capture, Command, RequestId};

    served.seed(|home| {
        let submit = |home: &mut _, id: &str, text: &str| {
            let command = Command::Ask {
                request: RequestId(id.to_owned()),
                target: NavigationTarget::Global,
                capture: Capture::Typed(text.to_owned()),
            };
            work::submit(home, "local", &command)
                .expect("submit")
                .expect("receipt")
                .task
        };
        let root = submit(home, "req-root", "build schema");
        let left = submit(home, "req-left", "wire api");
        let right = submit(home, "req-right", "paint board");
        let join = submit(home, "req-join", "ship release");
        work::open_plan(
            home,
            "diamond",
            [
                Step {
                    id: root.clone(),
                    work: "Build schema".into(),
                    parents: std::collections::BTreeSet::new(),
                    tags: ["core".into()].into_iter().collect(),
                },
                Step {
                    id: left.clone(),
                    work: "Wire API".into(),
                    parents: [root.clone()].into_iter().collect(),
                    tags: ["backend".into()].into_iter().collect(),
                },
                Step {
                    id: right.clone(),
                    work: "Paint board".into(),
                    parents: [root.clone()].into_iter().collect(),
                    tags: ["ui".into()].into_iter().collect(),
                },
                Step {
                    id: join.clone(),
                    work: "Ship release".into(),
                    parents: [left.clone(), right.clone()].into_iter().collect(),
                    tags: ["release".into()].into_iter().collect(),
                },
            ],
        )
        .expect("open diamond plan");
        (root.0, left.0, right.0, join.0)
    })
}

#[gpui::test]
fn diamond_plan_shows_blocked_then_ready_and_matches_engine_steps(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), ANSWERS);
    let served = open(folder.path());
    let (root, left, right, join) = seed_diamond_plan(&served);

    let before = LiveWorkspace::new(Rc::clone(&served));
    let find = |ws: &LiveWorkspace, key: &str| {
        ws.first_mates()[0]
            .crew
            .iter()
            .find(|c| c.key == key)
            .expect("crewmate")
            .clone()
    };
    assert_eq!(find(&before, &root).state, CrewState::Queued);
    assert_eq!(find(&before, &left).state, CrewState::Blocked);
    assert_eq!(find(&before, &right).state, CrewState::Blocked);
    assert_eq!(find(&before, &join).state, CrewState::Blocked);
    assert_eq!(before.task_tags(&left), vec!["backend"]);
    assert_eq!(before.task_tags(&right), vec!["ui"]);
    assert_eq!(before.task_tags(&join), vec!["release"]);

    let (shell, visual) = common::open_with(cx, Rc::new(before));
    common::press(visual, "enter");
    visual.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(Stage::Board, window, cx);
        });
    });
    visual.run_until_parked();
    common::assert_seen(visual, &["Tag backend", "Tag ui", "Tag release"]);

    visual.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(Stage::Record(join.clone()), window, cx);
        });
    });
    visual.run_until_parked();
    let expected_deps = format!("Depends on: {left}, {right}");
    common::assert_seen(
        visual,
        &[
            &expected_deps,
            "Tags: release",
            "Build schema",
            &format!("Wire API ({root})"),
            &format!("Paint board ({root})"),
            &format!("Ship release ({left}, {right})"),
        ],
    );
    for invented in [
        "Read the task",
        "Make the plan",
        "Change the code",
        "Run checks",
        "Review",
        "Hand over",
    ] {
        assert!(!common::seen(visual, invented), "invented step {invented}");
    }

    let root_for_run = root.clone();
    served.seed(move |home| {
        desktop::queue_run(home, &root_for_run).expect("queue root");
    });

    let deadline = Instant::now() + Duration::from_secs(300);
    let final_ws = loop {
        served.settle();
        let ws = LiveWorkspace::new(Rc::clone(&served));
        ws.pump();
        let ws = LiveWorkspace::new(Rc::clone(&served));
        if [&root, &left, &right, &join]
            .iter()
            .all(|k| find(&ws, k).state == CrewState::Landed)
        {
            break ws;
        }
        assert!(Instant::now() < deadline, "{:?}", ws.first_mates()[0].crew);
        std::thread::sleep(Duration::from_millis(20));
    };

    for key in [&root, &left, &right, &join] {
        assert_eq!(find(&final_ws, key).state, CrewState::Landed);
        let notes = fs::read_to_string(folder.path().join(format!("home/copies/{key}/notes.txt")))
            .expect("notes written");
        assert_eq!(
            notes.lines().count(),
            1,
            "task {key} must release and run exactly once"
        );
    }
}

#[gpui::test]
fn parallel_crewmates_editing_same_relative_path_show_distinct_copies(cx: &mut TestAppContext) {
    use std::process::Command as ProcessCommand;

    const WRITE_SHARED: &str = r#"
read line
pwd > shared.txt
printf '{"type":"result","is_error":false,"session_id":"s1","result":"edited shared.txt"}\n'
"#;

    let folder = tempfile::tempdir().expect("a temporary folder");
    let repo = folder.path().join("repo");
    fs::create_dir_all(&repo).expect("repo dir");
    let git = |args: &[&str]| {
        let status = ProcessCommand::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@orbist.dev"]);
    git(&["config", "user.name", "Orbist Test"]);
    fs::write(repo.join("shared.txt"), "base\n").expect("seed file");
    git(&["add", "shared.txt"]);
    git(&["commit", "-q", "-m", "init"]);

    agent(folder.path(), WRITE_SHARED);
    let served = open(folder.path());
    let repo_for_seed = repo.clone();
    let project_id = served.seed(move |home| {
        let id = orbist_engine::work::register(
            home,
            &repo_for_seed,
            std::slice::from_ref(&repo_for_seed),
        )
        .expect("register project");
        orbist_engine::work::finish_setup(home, id).expect("finish setup");
        orbist_engine::work::create_project(home, id, "parallel edits").expect("create project");
        id.0
    });
    let mate_id = format!("project/{project_id}");

    let ws = LiveWorkspace::new(Rc::clone(&served));
    assert!(ws.ask(&mate_id, "first edit to shared.txt"));
    assert!(ws.ask(&mate_id, "second edit to shared.txt"));

    let deadline = Instant::now() + Duration::from_secs(300);
    let settled_ws = loop {
        served.settle();
        let ws = LiveWorkspace::new(Rc::clone(&served));
        ws.pump();
        let ws = LiveWorkspace::new(Rc::clone(&served));
        let mate = ws.first_mates().iter().find(|m| m.id == mate_id);
        if let Some(mate) = mate
            && mate.crew.len() == 2
            && mate.crew.iter().all(|c| c.state == CrewState::Landed)
        {
            break ws;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    };

    let mate = settled_ws
        .first_mates()
        .iter()
        .find(|m| m.id == mate_id)
        .expect("project mate");
    let first_key = mate.crew[0].key.clone();
    let second_key = mate.crew[1].key.clone();
    let first_copy = mate.crew[0].copy_path.clone().expect("first copy path");
    let second_copy = mate.crew[1].copy_path.clone().expect("second copy path");
    assert_ne!(first_copy, second_copy, "copies must be distinct");

    let first_content =
        fs::read_to_string(Path::new(&first_copy).join("shared.txt")).expect("first shared.txt");
    let second_content =
        fs::read_to_string(Path::new(&second_copy).join("shared.txt")).expect("second shared.txt");
    assert_ne!(
        first_content.trim(),
        second_content.trim(),
        "each isolated copy must preserve its own edit"
    );

    let (shell, visual) = common::open_with(cx, Rc::new(settled_ws));
    common::press(visual, "enter");
    for (key, copy) in [(&first_key, &first_copy), (&second_key, &second_copy)] {
        let mate_id = mate_id.clone();
        let key = key.clone();
        visual.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.activate(&mate_id, window, cx);
                shell.show_stage(Stage::Record(key), window, cx);
            });
        });
        visual.run_until_parked();
        common::assert_seen(visual, &[&format!("Working copy: {copy}")]);
    }
}

#[path = "live_run/delivery.rs"]
mod delivery;

#[test]
fn always_reuses_only_the_reviewed_action_until_revoked() {
    use orbist_desktop::sources::SecretSource;
    let folder = tempfile::tempdir().expect("folder");
    let state = folder.path().join("home");
    fs::create_dir(&state).expect("home");
    fs::write(
        state.join("managed-policy.json"),
        r#"{"agent/Bash":"Ask","agent/Delete":"Deny","mcp.launch":"Ask"}"#,
    )
    .expect("policy");
    let asks = ASKS.replace("cargo publish", "cargo build");
    let (_, tail) = asks
        .split_once("echo '{\"type\":\"control_request\"")
        .expect("request");
    let (body, _) = tail
        .split_once("echo '{\"type\":\"result\"")
        .expect("result");
    let request = format!("echo '{{\"type\":\"control_request\"{body}");
    let repeated = format!(
        "{}{}{}{}",
        request,
        request.replace("r1", "r2"),
        request
            .replace("r1", "r3")
            .replace("cargo build", "cargo check"),
        request.replace("r1", "r4")
    );
    agent(folder.path(), &asks.replace(&request, &repeated));
    let home = open(folder.path());
    assert_eq!(
        home.permissions().managed,
        Some(("managed-policy.json".into(), 3))
    );
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "publish"));
    let next = |previous: &str| {
        pumped(&home, |workspace| {
            workspace
                .deck("global")
                .into_iter()
                .find(|card| card.chip == Chip::RequiredAction && card.id != previous)
        })
    };
    let first = next("");
    assert!(
        first
            .actions
            .iter()
            .any(|a| a.label == "Always for this project")
    );
    LiveWorkspace::new(Rc::clone(&home))
        .decide(&first, "Always for this project", false)
        .expect("approve");
    let changed = next(&first.id);
    assert_eq!(changed.lead, "Claude wants to run `cargo check`");
    assert_eq!(
        fs::read_to_string(folder.path().join("bin/answers"))
            .expect("answers")
            .matches("\"behavior\":\"allow\"")
            .count(),
        2
    );
    let grants = home.permissions().grants;
    assert_eq!(grants.len(), 1);
    home.revoke_always(&grants[0].id);
    home.settle();
    assert!(home.permissions().grants[0].ended);
    LiveWorkspace::new(Rc::clone(&home))
        .decide(&changed, "Deny", false)
        .expect("deny");
    let again = next(&changed.id);
    assert_eq!(again.lead, first.lead);
    LiveWorkspace::new(Rc::clone(&home))
        .decide(&again, "Deny", false)
        .expect("deny");
    settled(&home);
}

#[test]
fn unmanaged_settings_have_no_organization_row() {
    use orbist_desktop::sources::SecretSource;
    let folder = tempfile::tempdir().expect("folder");
    assert!(open(folder.path()).permissions().managed.is_none());
}

#[test]
fn only_active_overrides_the_native_model_for_an_ordinary_ask() {
    use orbist_desktop::sources::ModelSource;
    use orbist_engine::execution::{Model, refresh_models, select_model};

    for mode in 0..3 {
        let folder = tempfile::tempdir().expect("temporary home");
        agent(
            folder.path(),
            r#"
read line
case " $* " in
    *" --model local-model "*) model=local ;;
    *) model=baseline ;;
esac
printf '{"type":"result","is_error":false,"session_id":"s1","result":"%s"}\n' "$model"
"#,
        );
        let home = open(folder.path());
        home.seed(|engine| {
            let journal = &mut desktop::Journal(engine);
            let model = Model {
                name: "local-model".into(),
                reasoning: None,
                speed: None,
            };
            refresh_models(journal, Harness::Claude, std::slice::from_ref(&model))
                .expect("list models");
            select_model(journal, "system-claude", Harness::Claude, &model).expect("slot");
        });
        home.set_routing_mode(mode);
        home.settle();
        assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write the notes"));
        home.settle();
        let landed = settled(&home);
        assert_eq!(
            crew(&landed).note,
            if mode == 0 { "local" } else { "baseline" }
        );
        assert_eq!(
            home.models()
                .route
                .iter()
                .any(|(name, value)| name == "Preview" && value.contains("local-model")),
            mode == 1
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn suspend_flushes_fresh_edits_to_a_recoverable_copy() {
    let folder = tempfile::tempdir().expect("folder");
    let home = checkpoint(folder.path(), 500);
    let path = folder.path().join("home/copies/t1/notes.txt");
    let start = Instant::now();
    fs::write(&path, "just before suspend").expect("edit");
    home.before_sleep();
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    let workspace = LiveWorkspace::new(Rc::clone(&home));
    let at = workspace
        .recovery("t1")
        .expect("record")
        .confirmed_at
        .expect("captured");
    assert_ne!(at, CAPTURE);
    let destination = folder.path().join("recovered");
    let into = destination.clone();
    home.seed(move |home| {
        let journal = desktop::Journal(home);
        let point =
            orbist_fleet::Checkpoint::latest(&journal, &orbist_engine::AttemptId("t1".into()))
                .expect("read")
                .expect("point");
        assert_eq!(point.captured_at, at);
        orbist_fleet::restore(&journal, &point, &into).expect("restore");
    });
    assert_eq!(
        fs::read_to_string(destination.join("notes.txt")).expect("copy"),
        "just before suspend"
    );
}

#[test]
fn busy_checkout_offers_a_file_free_rewind() {
    use orbist_fleet::checkpoint::checkout::Reservation;
    let folder = tempfile::tempdir().expect("folder");
    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write notes"));
    home.settle();
    let workspace = settled(&home);
    let at = workspace
        .recovery("t1")
        .expect("record")
        .confirmed_at
        .expect("point");
    let dir = folder.path().join("home/copies/t1");
    let path = dir.join("notes.txt");
    let _one = Reservation::turn(&dir, "Build docs").expect("lease");
    let _two = Reservation::turn(&dir, "Publish docs").expect("lease");
    fs::write(&path, "new edits").expect("edit");
    workspace.restore_checkpoint("t1", at).expect("restore");
    home.settle();
    let offered = LiveWorkspace::new(Rc::clone(&home));
    let card = offered
        .deck("global")
        .into_iter()
        .find(|c| c.id.starts_with("rewind/"))
        .expect("busy");
    assert!(card.lead.contains("Build docs") && card.lead.contains("Publish docs"));
    assert_eq!(card.actions[0].label, "Rewind conversation only");
    assert_eq!(fs::read_to_string(&path).expect("busy"), "new edits");
    assert_eq!(
        home.seed(|home| desktop::turns(home, "t1").expect("turns").len()),
        1
    );
    offered
        .decide(&card, "Rewind conversation only", false)
        .expect("rewind");
    home.settle();
    assert!(home.seed(|home| desktop::turns(home, "t1").expect("turns").is_empty()));
    assert_eq!(fs::read_to_string(path).expect("rewound"), "new edits");
    assert!(
        !LiveWorkspace::new(Rc::clone(&home))
            .deck("global")
            .iter()
            .any(|c| c.id == card.id)
    );
}

#[test]
fn killed_writer_is_reconciled_without_a_second_write() {
    use orbist_engine::execution::{self, Admission};
    use orbist_policy::{Operation, Permission};
    let folder = tempfile::tempdir().expect("folder");
    let home = checkpoint(folder.path(), 500);
    let destination = folder.path().to_owned();
    home.seed(move |home| {
        let peer = home.identity().clone();
        let authority = orbist_fleet::Coordinator::new(peer.clone(), ([127, 0, 0, 1], 0).into());
        let mut journal = desktop::Journal(home);
        execution::permit(&mut journal, "file.write", Permission::Allow).expect("policy");
        let operation = Operation {
            actor: "worker".into(),
            project: "global".into(),
            task: "t1".into(),
            attempt: "1".into(),
            step: "save".into(),
            pin: peer.node_key.0.clone(),
            selection: "local".into(),
            action: "file.write".into(),
            command_revision: 1,
            inputs: [
                ("path".into(), "result".into()),
                ("contents".into(), "private payload".into()),
            ]
            .into(),
            data_version: "1".into(),
            scope: "save".into(),
            destination: destination.display().to_string(),
            policy_revision: execution::policy_revision(&journal, "file.write").expect("revision"),
            config_revision: 1,
            secrets: std::collections::BTreeMap::new(),
        };
        let request = execution::Request {
            effect: "save",
            operation: &operation,
            peer: &peer,
            now: 0,
        };
        assert!(matches!(
            execution::commit(&mut journal, &authority, &request),
            Ok(Admission::Invoke(_))
        ));
        let status = std::process::Command::new("sh")
            .current_dir(destination)
            .args(["-c", "printf 'private payload' >> result; kill -KILL $$"])
            .status()
            .expect("writer");
        assert!(!status.success());
        assert!(matches!(
            execution::commit(&mut journal, &authority, &request),
            Err(execution::Refused::Effect(execution::EffectError::Held))
        ));
    });
    drop(home);
    let home = open(folder.path());
    let failed = settled(&home);
    let card = failed.deck("global").remove(0);
    assert_eq!(card.chip, Chip::Attention);
    assert!(card.lead.contains("Uncertain") && card.lead.contains("file.write"));
    assert!(!card.lead.contains("private payload"));
    assert_eq!(card.actions[0].label, "Reconcile");
    let path = folder.path().join("result");
    let modified = fs::metadata(&path).expect("file").modified().expect("time");
    failed.decide(&card, "Reconcile", false).expect("reconcile");
    home.settle();
    assert!(home.seed(|home| {
        execution::effect(&desktop::Journal(home), "save")
            .expect("journal")
            .expect("effect")
            .result
            .is_some()
    }));
    assert_eq!(
        fs::read_to_string(&path).expect("result"),
        "private payload"
    );
    assert_eq!(
        fs::metadata(path).expect("file").modified().expect("time"),
        modified
    );
    assert!(
        !LiveWorkspace::new(Rc::clone(&home))
            .deck("global")
            .iter()
            .any(|c| c.id == card.id)
    );
}

#[test]
fn automation_pause_and_exact_approval_survive_reopening_the_home() {
    use orbist_desktop::sources::AutomationSource;
    let folder = tempfile::tempdir().expect("temporary home");
    let home = open(folder.path());
    home.create_rule();
    home.settle();
    home.edit_rule(0, "write the notes");
    home.settle();
    assert!(!home.approve(0, "different"));
    let text = home.rules()[0].declared();
    assert!(home.approve(0, &text));
    home.settle();
    home.pause_rule(0, true);
    home.pause_all();
    home.settle();
    drop(home);
    let home = open(folder.path());
    assert!(home.all_paused());
    home.resume_all();
    home.settle();
    assert!(home.rules()[0].paused);
    home.pause_rule(0, false);
    home.settle();
    assert_eq!(home.rules()[0].state(), "On");
    home.seed(|engine| {
        let saved = desktop::rules(engine).expect("saved rules").remove(0);
        desktop::save_rule_at(engine, &saved, Some(0)).expect("last observed tick");
    });
    drop(home);
    let home = open(folder.path());
    home.seed(|_| ());
    home.settle();
    assert_eq!(home.history(0).len(), 1);
    drop(home);
    let home = open(folder.path());
    home.seed(|_| ());
    home.settle();
    assert_eq!(home.history(0).len(), 1);
    assert_eq!(home.notes(0), "Scheduled by approved automation");
    home.edit_rule(0, "new wording");
    home.settle();
    assert_eq!(home.rules()[0].state(), "Draft");
}
