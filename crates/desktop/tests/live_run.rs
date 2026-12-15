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
        format!("#!/bin/sh\n[ \"$1\" = --version ] && echo 9.9 && exit 0\n{body}"),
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
    home.settle();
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

    agent(folder.path(), ANSWERS);
    failed.decide(&card, "Retry", false).expect("retried");
    home.settle();
    assert_eq!(crew(&settled(&home)).state, CrewState::Landed);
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
        assert_eq!(card.lead, "Bash: cargo publish");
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
