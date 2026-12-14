#![allow(clippy::expect_used)]
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::TestAppContext;

use orbist_desktop::live::{Home, LiveWorkspace};
use orbist_desktop::model::{CrewState, Crewmate, Provider, Workspace};
use orbist_desktop::session::Stage;
use orbist_engine::desktop;
use orbist_engine::execution::{
    Authentication, Harness, Host, Method, Probe, Programs, Scrubber, Toolset, connect, set_toolset,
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
const HANGS: &str = "read line\nexec sleep 5\n";

fn agent(folder: &Path, body: &str) {
    let bin = folder.join("bin");
    fs::create_dir_all(&bin).expect("a bin folder");
    let program = bin.join("claude");
    fs::write(
        &program,
        format!("#!/bin/sh\n[ \"$1\" = --version ] && echo 9.9 && exit 0\n{body}"),
    )
    .expect("a fake agent");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
}

fn open(folder: &Path) -> Rc<Home> {
    let path = format!("{}:/usr/bin:/bin", folder.join("bin").display());
    Home::open_with(&folder.join("home"), Programs::confined(path, folder))
        .expect("a home in a temporary folder")
}

fn crew(workspace: &LiveWorkspace) -> Crewmate {
    workspace.first_mates()[0].crew[0].clone()
}

fn settled(home: &Rc<Home>) -> LiveWorkspace {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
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
    let started = LiveWorkspace::new(Rc::clone(&home));
    assert_eq!(crew(&started).state, CrewState::Working);
    assert_eq!(crew(&started).provider, Provider::Claude);

    let landed = settled(&home);
    assert_eq!(crew(&landed).state, CrewState::Landed);
    assert_eq!(crew(&landed).note, "done from [system]");
    assert_eq!(landed.tool_budget("t1"), Some((8, 8, false)));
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
    let landed = settled(&home);
    let (shell, cx) = common::open_with(cx, Rc::new(landed));
    common::press(cx, "enter");
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(Stage::Record("t1".to_owned()), window, cx);
        });
    });
    cx.run_until_parked();
    common::assert_seen(cx, &["Tools: 8 of 8"]);
}

#[test]
fn an_agent_over_its_tool_budget_is_held_and_says_by_how_much() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    let tools = ["task_create", "task_status"].map(str::to_owned).to_vec();
    set_toolset(
        &mut desktop::Journal(&mut home.coordinator()),
        "t1",
        &Toolset { tools, limit: 1 },
    )
    .expect("a toolset");
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write the notes"));
    let held = settled(&home);
    assert_eq!(crew(&held).state, CrewState::Failed);
    assert_eq!(held.tool_budget("t1"), Some((2, 1, true)));
}

#[test]
fn a_managed_login_runs_in_its_own_home_and_pinning_the_system_login_does_not() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    let scrubber = Scrubber::new(Vec::new()).expect("a scrubber");
    connect(
        &mut desktop::Journal(&mut home.coordinator()),
        &mut SignedIn,
        &scrubber,
        Harness::Claude,
        Method::Subscription,
    )
    .expect("a sign-in");
    let workspace = LiveWorkspace::new(Rc::clone(&home));
    assert_eq!(workspace.login_mode("global"), "Auto");

    assert!(workspace.ask("global", "first"));
    assert_eq!(crew(&settled(&home)).note, "done from [team]");

    workspace
        .choose_login("global", "Pinned:system-claude")
        .expect("the system login");
    assert_eq!(workspace.login_mode("global"), "Pinned:system-claude");
    assert!(workspace.ask("global", "second"));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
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
    let failed = settled(&home);
    assert_eq!(crew(&failed).state, CrewState::Failed);
    let card = failed.deck("global").remove(0);

    agent(folder.path(), ANSWERS);
    failed.decide(&card, "Retry", false).expect("retried");
    assert_eq!(crew(&settled(&home)).state, CrewState::Landed);
}

#[test]
fn a_run_cut_off_by_a_restart_resumes() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    agent(folder.path(), HANGS);
    let home = open(folder.path());
    assert!(LiveWorkspace::new(Rc::clone(&home)).ask("global", "write the notes"));
    assert_eq!(
        crew(&LiveWorkspace::new(Rc::clone(&home))).state,
        CrewState::Working
    );
    drop(home);

    agent(folder.path(), ANSWERS);
    let home = open(folder.path());
    assert_eq!(crew(&settled(&home)).state, CrewState::Landed);
}
