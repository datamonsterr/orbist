#![allow(clippy::expect_used, clippy::too_many_lines)]
#![cfg(unix)]

mod common;

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use common::served::Served;
use common::{assert_seen, click, open_with, press, type_into};
use gpui::{Entity, TestAppContext, VisualTestContext};
use orbist_desktop::keys::Command;
use orbist_desktop::live::{Home, LiveWorkspace, save_copy};
use orbist_desktop::model::Workspace;
use orbist_desktop::pages::SettingsTab;
use orbist_desktop::sources::{
    AppearanceSource, AutomationSource, CostKind, DeviceSource, IntegrationSource,
    IntelligenceSource, ModelSource, ObserveSource, ProjectSource, RunbookSource, SecretSource,
    UsageSource,
};
use orbist_desktop::ui::Shell;
use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::execution::{
    Authentication, CommandReader, Harness, Host, Method, Model, Probe, Programs, Scrubber,
    connect, refresh_models, select_model, set_price, spend, spend_at, spend_reported_at,
    take_reading,
};
use orbist_engine::{desktop, work};
use secrecy::SecretString;

fn home(folder: &Path) -> Served {
    Served::new(folder, Programs::none())
}

fn window<'a>(
    cx: &'a mut TestAppContext,
    home: &Rc<Home>,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    open_with(cx, Rc::new(LiveWorkspace::new(Rc::clone(home))))
}

fn project(folder: &Path, home: &Home, name: &str) -> String {
    let path = folder.join(name);
    fs::create_dir_all(&path).expect("a project folder");
    home.add_project(&path.to_string_lossy(), &format!("Build {name}"))
        .expect("add project");
    home.settle();
    let id = home.projects().len();
    format!("project/{id}")
}

fn asks(home: &Home, target: NavigationTarget) -> Vec<String> {
    work::tasks(&home.coordinator(), target)
        .expect("readable tasks")
        .into_iter()
        .map(|task| task.input)
        .collect()
}

fn active(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |shell, _| shell.session().active().to_owned())
}

fn activate(shell: &Entity<Shell>, cx: &mut VisualTestContext, mate: &str) {
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.activate(mate, window, cx));
    });
    cx.run_until_parked();
}

#[gpui::test]
fn first_run_needs_no_import_and_no_git(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    assert_eq!(
        LiveWorkspace::new(Rc::clone(&first)).legacy_installs(),
        Vec::<String>::new()
    );
    let (shell, cx) = window(cx, &first);
    assert!(shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    press(cx, "enter");
    assert!(!shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    assert!(!LiveWorkspace::new(Rc::clone(&first)).needs_first_run());
}

#[gpui::test]
fn fresh_settings_cannot_send_secret_import_to_an_absent_agent(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("temporary folder");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Secrets);
    click(cx, "Move · No accounts");
    assert_seen(cx, &["Settings page"]);
    assert_eq!(shell.read_with(cx, Shell::composer_text), "");
}

#[gpui::test]
fn an_unsaved_ask_stays_in_the_composer_until_retry(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("temporary folder");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    type_into(cx, "keep these words");
    first.settle();
    let blocked = folder.path().join("home/outbox.next");
    fs::create_dir(&blocked).expect("block replacement");
    press(cx, "enter");
    first.settle();
    assert_eq!(
        shell.read_with(cx, Shell::composer_text),
        "keep these words"
    );
    assert_eq!(asks(&first, NavigationTarget::Global), Vec::<String>::new());
    fs::remove_dir(blocked).expect("restore storage");
    press(cx, "enter");
    first.settle();
    assert_eq!(asks(&first, NavigationTarget::Global), ["keep these words"]);
}

#[gpui::test]
fn a_typed_ask_is_a_durable_task_in_its_project(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    {
        let first = home(folder.path());
        let notes = project(folder.path(), &first, "notes");
        let (shell, cx) = window(cx, &first);
        press(cx, "enter");
        activate(&shell, cx, &notes);
        type_into(cx, "index the field notes");
        press(cx, "enter");
        first.settle();
        assert_eq!(shell.read_with(cx, Shell::composer_text), "");
        assert_eq!(
            asks(&first, NavigationTarget::Project(ProjectId(1))),
            ["index the field notes"]
        );
        assert_eq!(asks(&first, NavigationTarget::Global), Vec::<String>::new());
        tick(&shell, cx, &first);
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.show_stage(orbist_desktop::session::Stage::Knowledge, window, cx);
            });
        });
        assert_seen(cx, &["Knowledge graph"]);
        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    cx.run_until_parked();
    let again = home(folder.path());
    assert_eq!(
        asks(&again, NavigationTarget::Project(ProjectId(1))),
        ["index the field notes"]
    );
}

#[gpui::test]
fn each_first_mate_keeps_its_own_draft_session_and_place(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let notes = project(folder.path(), &first, "notes");
    let apps = project(folder.path(), &first, "apps");
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    assert_eq!(active(&shell, cx), "global");
    activate(&shell, cx, &notes);
    type_into(cx, "half a thought");
    activate(&shell, cx, &apps);
    assert_eq!(shell.read_with(cx, Shell::composer_text), "");
    press(cx, "ctrl-tab");
    cx.simulate_modifiers_change(gpui::Modifiers::control());
    cx.simulate_modifiers_change(gpui::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(active(&shell, cx), notes);
    assert_eq!(shell.read_with(cx, Shell::composer_text), "half a thought");
    first.settle();
    let coordinator = first.coordinator();
    let references: std::collections::BTreeSet<String> = [
        NavigationTarget::Global,
        NavigationTarget::Project(ProjectId(1)),
        NavigationTarget::Project(ProjectId(2)),
    ]
    .into_iter()
    .map(|target| {
        work::session(&coordinator, target)
            .expect("a session")
            .reference
    })
    .collect();
    assert_eq!(references.len(), 3);
    drop(coordinator);
    let workspace = LiveWorkspace::new(Rc::clone(&first));
    let resume = workspace.resume().expect("a saved view");
    assert_eq!(resume.active, notes);
    assert_eq!(resume.recent[..2], [notes.clone(), apps]);
    assert_eq!(resume.drafts, [(notes, "half a thought".to_owned())]);
}

#[gpui::test]
fn a_notice_opens_its_card_and_the_answer_records_the_update_seen(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let notes = question(folder.path(), &first);
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    assert_eq!(active(&shell, cx), "global");
    click(cx, "t1: Which phone?");
    assert_eq!(active(&shell, cx), notes);
    assert_seen(cx, &["Which phone?"]);
    click(cx, "Your own answer");
    type_into(cx, "the old one");
    press(cx, "enter");
    first.settle();
    let decisions = first.decisions();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].card, "t1");
    assert_eq!(decisions[0].update, "Which phone?");
    assert_eq!(decisions[0].answer, "the old one");
    assert_eq!(
        work::blocked(&first.coordinator(), "t1").expect("readable questions"),
        Vec::<String>::new()
    );
}

#[gpui::test]
fn every_settings_page_opens_on_an_empty_home(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    for tab in [
        SettingsTab::General,
        SettingsTab::Appearance,
        SettingsTab::Keyboard,
        SettingsTab::Panels,
        SettingsTab::Projects,
        SettingsTab::Intelligence,
        SettingsTab::Models,
        SettingsTab::Routing,
        SettingsTab::Limits,
        SettingsTab::Runbooks,
        SettingsTab::Automation,
        SettingsTab::Integrations,
        SettingsTab::Secrets,
        SettingsTab::Devices,
        SettingsTab::Usage,
    ] {
        common::show_settings(&shell, cx, tab);
        assert_seen(cx, &["Settings page"]);
    }
}

fn commit_standup(repo: &Path, text: &str) {
    let declaration = repo.join(".orbist/rules/1.txt");
    fs::create_dir_all(repo.join(".orbist/rules")).expect("rule directory");
    fs::write(&declaration, text).expect("project declaration");
    for args in [
        &["init", "-b", "main"][..],
        &["add", ".orbist/rules/1.txt"],
        &["commit", "-m", "Declare standup"],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.org"])
                .args(args)
                .status()
                .expect("git")
                .success()
        );
    }
}

#[gpui::test]
fn settings_pages_show_what_the_engine_holds(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    project(folder.path(), &first, "notes");
    first.seed(|engine| {
        let github = work::Integration {
            name: "github".into(),
            external: true,
            actions: vec!["push".into()],
            ..work::Integration::default()
        };
        work::configure_integration(engine, &github).expect("an integration");
        work::save_runbook(engine, ProjectId(1), "release", "tag, then publish")
            .expect("a runbook");
        let journal = &mut desktop::Journal(engine);
        let model = Model {
            name: "claude-sonnet-5-5".into(),
            reasoning: Some("high".into()),
            speed: None,
        };
        refresh_models(journal, Harness::Claude, std::slice::from_ref(&model)).expect("a list");
        select_model(journal, "Deep", Harness::Claude, &model).expect("a slot");
        spend(journal, "work account", "t1", 1200).expect("a charge");
        desktop::save_rule(
            engine,
            &desktop::Rule {
                id: 0,
                name: "Standup".into(),
                project: Some(1),
                when: "every day at 09:00".into(),
                what: "write the notes.".into(),
                only_if: String::new(),
                minutes: 5,
                zone: "UTC".into(),
                approved: None,
            },
        )
        .expect("a rule");
    });
    first
        .add_secret("DEPLOY_KEY", "sk-never-stored")
        .expect("store credential");
    first.settle();

    let integration = first.integrations().remove(0);
    assert_eq!(integration.name, "github");
    assert!(!integration.checked);
    first.set_paused("github", true);
    first.settle();
    first.set_action("github", "push", false);
    first.settle();
    let integration = first.integrations().remove(0);
    assert!(integration.paused && !integration.actions[0].on);

    assert_eq!(first.runbooks()[0].name, "release");
    first.toggle_runbook("release");
    first.settle();
    assert!(!first.runbooks()[0].on);

    assert_eq!(first.models().levels[0].preferred, "claude-sonnet-5-5");
    assert_eq!(first.usage(30, 0).total.tokens, "1200");
    assert_eq!(first.secrets().secrets[0].name, "DEPLOY_KEY");

    let rule = first.rules().remove(0);
    assert_eq!((rule.project.as_str(), rule.state()), ("notes", "Draft"));
    commit_standup(&folder.path().join("notes"), &rule.declared());
    assert!(first.approve(0, &rule.declared()));
    first.settle();
    assert_eq!(first.rules()[0].state(), "On");

    drop(first);
    let reopened = home(folder.path());
    assert_eq!(reopened.rules()[0].state(), "On");
    assert_eq!(reopened.secrets().secrets.len(), 1);
    assert_vault_after_restart(&reopened, folder.path());

    let (shell, cx) = window(cx, &reopened);
    press(cx, "enter");
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.tray(orbist_desktop::tray::TrayAction::PauseAll, window, cx);
        });
    });
    reopened.settle();
    assert!(work::all_paused(&reopened.coordinator()).expect("scheduler state"));
    reopened.resume_all();
    reopened.settle();
    assert!(!work::all_paused(&reopened.coordinator()).expect("scheduler state"));
    for (tab, shown) in [
        (SettingsTab::Integrations, "github"),
        (SettingsTab::Runbooks, "release: View"),
        (SettingsTab::Secrets, "DEPLOY_KEY: not in use"),
        (SettingsTab::Automation, "Standup: Open"),
    ] {
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.show_settings(tab, window, cx));
        });
        cx.run_until_parked();
        assert_seen(cx, &[shown]);
    }
}

#[gpui::test]
fn a_new_question_is_announced_once_and_a_click_opens_its_card(cx: &mut TestAppContext) {
    notice_playback(cx, false, true, &[30]);
}

#[gpui::test]
fn muted_card_still_opens(cx: &mut TestAppContext) {
    notice_playback(cx, true, true, &[]);
}

#[gpui::test]
fn silent_notices_still_open(cx: &mut TestAppContext) {
    notice_playback(cx, false, false, &[]);
}

fn notice_playback(cx: &mut TestAppContext, muted: bool, sound: bool, expected: &[u8]) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let notes = project(folder.path(), &first, "notes");
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    activate(&shell, cx, &notes);
    type_into(cx, "Add search");
    press(cx, "enter");
    activate(&shell, cx, "global");

    let played = Rc::new(RefCell::new(Vec::new()));
    let mut voice = first.voice();
    voice.volume = 30;
    voice.muted = muted;
    let mut prefs = first.appearance();
    prefs.notice_sound = sound;
    first.set_appearance(prefs);
    first.set_voice(voice);
    let posted = Rc::new(RefCell::new(Vec::new()));
    let clicks = Rc::new(RefCell::new(Vec::new()));
    cx.update(|window, cx| {
        let (posted, clicks) = (Rc::clone(&posted), Rc::clone(&clicks));
        shell.update(cx, |shell, cx| {
            let played = Rc::clone(&played);
            shell.watch_notices(
                move |volume| played.borrow_mut().push(volume),
                move |notice| posted.borrow_mut().push(notice.clone()),
                move || clicks.borrow_mut().pop(),
                window,
                cx,
            );
        });
    });

    first
        .seed(|engine| work::block(engine, "t1", "Which key?"))
        .expect("a question");
    for _ in 0..3 {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    }
    let announced: Vec<_> = posted
        .borrow()
        .iter()
        .map(|notice| notice.id.clone())
        .collect();
    assert_eq!(announced, ["Which key?"]);
    assert_eq!(played.borrow().as_slice(), expected);
    assert_eq!(active(&shell, cx), "global");

    clicks.borrow_mut().push("Which key?".to_owned());
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(active(&shell, cx), notes);
    assert_seen(cx, &["Decision, Add search"]);
}

#[test]
fn the_commit_identity_comes_from_the_engine() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    first
        .seed(|engine| {
            desktop::save_identity(
                engine,
                &desktop::Author {
                    name: "octo-example".into(),
                    email: "octo@example.com".into(),
                },
            )
        })
        .expect("an identity");
    let who = first.identity();
    assert_eq!(
        (who.name.as_str(), who.email.as_str()),
        ("octo-example", "octo@example.com")
    );
}

#[gpui::test]
fn live_mcp_setup_and_health_need_no_account(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().expect("temporary folder");
    let path = folder.path().join("docs");
    fs::write(
        &path,
        r#"#!/bin/sh
read -r init
echo '{"id":1,"result":{}}'
read -r ready
read -r list
echo '{"id":2,"result":{"_meta":{"account":"taylor"},"tools":[{"name":"read"}]}}'
"#,
    )
    .expect("server");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("executable");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Integrations);
    click(cx, "Connect: MCP server");
    click(cx, "Integration name");
    type_into(cx, "docs");
    click(cx, "Absolute program path or HTTPS URL");
    type_into(cx, &path.to_string_lossy());
    click(cx, "Connect MCP");
    first.settle();
    let row = first.integrations().remove(0);
    assert_eq!(row.signed_in.as_deref(), Some("taylor"));
    assert!(row.healthy && row.checked_at.is_some() && row.actions[0].ask);
    assert_eq!(first.identity().signed_in_on, (1, 1));
    assert_eq!(shell.read_with(cx, Shell::composer_text), "");
    common::show_settings(&shell, cx, SettingsTab::Integrations);
    click(cx, "docs: Actions");
    click(cx, "docs read: Run");
    assert_seen(cx, &["Allow once"]);
    click(cx, "Cancel");
    fs::remove_file(path).expect("stop server");
    click(cx, "docs: Check now");
    first.settle();
    assert!(!first.integrations()[0].healthy);
}

#[test]
fn offline_skills_and_bundled_runbooks_are_live() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let first = home(folder.path());
    assert!(first.models().skills.contains("orbist-config (BuiltIn)"));
    let book = first
        .runbooks()
        .into_iter()
        .find(|b| !b.yours)
        .expect("built-in");
    first.toggle_runbook(&book.name);
    first.settle();
    assert!(
        first
            .runbooks()
            .iter()
            .any(|b| b.name == book.name && b.on != book.on)
    );
    first.copy_runbook(&book.name);
    first.settle();
    assert!(
        first
            .runbooks()
            .iter()
            .any(|b| b.yours && b.name == format!("My {}", book.name) && b.hint == book.hint)
    );
}

#[test]
fn a_runbook_proposal_is_shown_and_approved_or_dismissed() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    project(folder.path(), &first, "notes");
    let propose = |name: &str| {
        let proposal = desktop::Proposal {
            project: ProjectId(1),
            name: name.into(),
            steps: "tag, then publish".into(),
        };
        first
            .seed(move |engine| desktop::propose_runbook(engine, &proposal))
            .expect("a proposal");
    };
    assert_eq!(first.proposal(), None);
    propose("release");
    let facts = first.proposal().expect("a proposal to show");
    let shown: Vec<_> = facts
        .iter()
        .map(|fact| (fact.label.as_str(), fact.value.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            ("Runbook", "release"),
            ("Steps", "tag, then publish"),
            ("Scope", "notes"),
            ("Approval", "needed before it applies"),
        ]
    );
    first.approve_proposal(None);
    first.settle();
    assert_eq!(first.proposal(), None);
    assert_eq!(first.runbooks()[0].name, "release");
    propose("rollback");
    first.dismiss_proposal();
    first.settle();
    assert_eq!(first.proposal(), None);
    assert_eq!(first.runbooks().iter().filter(|book| book.yours).count(), 1);
}

#[test]
fn a_trace_lists_the_turns_the_engine_observed() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let notes = project(folder.path(), &first, "notes");
    assert!(LiveWorkspace::new(Rc::clone(&first)).ask(&notes, "index the field notes"));
    first.settle();
    let task = work::tasks(
        &first.coordinator(),
        NavigationTarget::Project(ProjectId(1)),
    )
    .expect("readable tasks")
    .remove(0)
    .id
    .0;
    first.seed(move |engine| {
        spend(&mut desktop::Journal(engine), "work account", &task, 400).expect("a charge");
        for (message, tokens, duration_ms, call_tokens, call_ms) in [
            ("reading the notes", 100, 1_500, 60, 400),
            ("writing the index", 300, 2_500, 220, 900),
        ] {
            let turn = desktop::Turn {
                message: message.into(),
                tokens,
                duration_ms,
                calls: vec![desktop::Call {
                    tool: "read".into(),
                    arguments: "notes.md".into(),
                    failed: tokens == 300,
                    duration_ms: call_ms,
                    tokens: call_tokens,
                }],
            };
            desktop::record_turn(engine, &task, &turn).expect("a turn");
        }
    });
    let trace = first.traces().remove(0);
    assert_eq!(trace.duration, "4s");
    let turns: Vec<_> = trace
        .turns
        .iter()
        .map(|turn| (turn.message.as_str(), turn.tokens.as_str(), turn.share))
        .collect();
    assert_eq!(
        turns,
        [
            ("reading the notes", "100", 25),
            ("writing the index", "300", 75)
        ]
    );
    let call = &trace.turns[1].calls[0];
    assert_eq!(
        (
            call.tool.as_str(),
            call.args.as_str(),
            call.cost.as_str(),
            call.failed
        ),
        ("read", "notes.md", "220 tok · 900ms", true)
    );
}

#[test]
fn usage_is_dated_priced_and_limited_to_the_period() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let day = 86_400_000;
    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970")
            .as_millis(),
    )
    .expect("a time");
    let today = now / day * day;
    first.seed(move |engine| {
        let journal = &mut desktop::Journal(engine);
        set_price(journal, "work account", 4_000_000).expect("a price");
        for (charge, amount, at) in [
            ("t1", 500_000, today),
            ("t2", 250_000, today - 2 * day),
            ("t3", 900_000, today - 40 * day),
        ] {
            spend_at(journal, "work account", charge, amount, at).expect("a charge");
        }
    });
    assert_eq!(
        first.usage(7, 1).recent,
        Vec::<orbist_desktop::sources::TaskSpend>::new()
    );
    let board = first.usage(7, 0);
    assert_eq!(
        (board.total.tokens.as_str(), board.total.cost.as_str()),
        ("750000", "$3.00")
    );
    assert_eq!(board.daily.len(), 7);
    let bars: Vec<_> = board
        .daily
        .iter()
        .map(|day| (day.amount.tokens.as_str(), day.share))
        .collect();
    assert_eq!(bars[4..], [("250000", 50), ("0", 0), ("500000", 100)]);
    assert_eq!(board.daily[6].amount.cost, "$2.00");
    assert_ne!(board.daily[6].date, board.daily[5].date);
    assert_eq!(board.recent.len(), 2);
    assert_eq!(first.usage(90, 0).total.tokens, "1650000");
}

struct Installed;

impl Host for Installed {
    fn probe(&mut self, _harness: Harness) -> Option<Probe> {
        Some(Probe {
            version: "2".into(),
            methods: vec![Method::Subscription],
        })
    }

    fn authenticate(&mut self, harness: Harness, _method: Method) -> Authentication {
        Authentication::Identity(format!("{harness:?}-team"))
    }
}

#[cfg(unix)]
fn signed_in(first: &Served, harnesses: &[Harness]) {
    let harnesses = harnesses.to_vec();
    first.seed(move |engine| {
    let scrubber = Scrubber::new([SecretString::from("unused-secret".to_owned())]).expect("one");
    let journal = &mut desktop::Journal(engine);
    for harness in harnesses {
        connect(
            journal,
            &mut Installed,
            &scrubber,
            harness,
            Method::Subscription,
        )
        .expect("a sign-in");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_millis();
    let resets = now + 2 * 3_600_000 + 10 * 60_000 + 30_000;
    let reader = CommandReader {
        program: "sh".into(),
        arguments: vec![
            "-c".into(),
            format!(
                "printf '%s' '{{\"window\":1,\"remaining\":250,\"limit\":1000,\"window_ms\":18000000,\"resets_at\":{resets}}}'"
            ),
        ],
    };
    take_reading(
        journal,
        &reader,
        "Claude-team",
        u64::try_from(now).expect("a time"),
    )
    .expect("a reading");
    });
}

#[cfg(unix)]
#[gpui::test]
fn account_allowance_reaches_the_status_bar_meter(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    signed_in(&first, &[Harness::Claude, Harness::Codex]);
    let accounts = first.intelligence().accounts;
    let claude = &accounts[0];
    assert_eq!((claude.used, claude.expected), (Some(75), Some(56)));
    assert_eq!(claude.reset.as_deref(), Some("in 2h 10m"));
    assert_eq!(
        (accounts[1].used, accounts[1].reset.as_deref()),
        (None, None)
    );
    assert_eq!(first.usage(7, 0).shortages, []);
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    assert_seen(cx, &["Claude quota 75% used"]);
    common::show_settings(&shell, cx, SettingsTab::Intelligence);
    assert_seen(
        cx,
        &[
            "Codex · Codex-team quota unknown",
            "Claude · Claude-team pace: 75% used, 56% expected, behind, resets in 2h 10m",
        ],
    );
    assert_eq!(claude.method, "Subscription");
    assert_eq!(claude.version, "2");
    assert_eq!(claude.machines, ["embedded"]);
    let as_of = first.intelligence().as_of;
    assert!(as_of.ends_with(" UTC"));
    click(cx, "Refresh");
    first.settle();
    let refreshed = first.intelligence();
    assert_eq!(refreshed.accounts[0].used, Some(75));
    assert_eq!(refreshed.as_of, format!("{as_of} · Refresh failed"));
}

#[gpui::test]
fn a_late_read_cannot_undo_a_live_shortage(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    signed_in(&first, &[Harness::Claude]);
    first.seed(|engine| {
        spend(&mut desktop::Journal(engine), "Claude-team", "spent", 250).expect("deplete");
    });
    signed_in(&first, &[Harness::Claude]);
    assert_eq!(first.intelligence().accounts[0].used, Some(100));
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Usage);
    assert_seen(
        cx,
        &[
            "Affected: Claude-team",
            "Resets: in 2h 10m",
            "Remedy: Wait for reset or switch accounts",
        ],
    );
    first.seed(|engine| {
        orbist_engine::execution::mark_stale(&mut desktop::Journal(engine), "Claude-team")
            .expect("stale");
    });
    assert_eq!(first.usage(7, 0).shortages, []);
    first.seed(|engine| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_millis();
        let reading = orbist_engine::execution::Reading {
            window: 2,
            remaining: 0,
            limit: Some(100),
            resets_at: None,
            window_ms: None,
            percentage: true,
        };
        orbist_engine::execution::apply_reading(
            &mut desktop::Journal(engine),
            "Claude-team",
            Ok(Some(reading)),
            u64::try_from(now).expect("clock"),
        )
        .expect("unknown reset");
    });
    common::show_settings(&shell, cx, SettingsTab::Usage);
    assert_seen(
        cx,
        &["Resets: time unknown", "Remedy: Choose another account"],
    );
}

#[cfg(unix)]
#[gpui::test]
fn the_meter_pins_a_login_or_leaves_the_choice_to_orbist(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    signed_in(&first, &[Harness::Claude]);
    let workspace = LiveWorkspace::new(Rc::clone(&first));
    let (_shell, cx) = window(cx, &first);
    press(cx, "enter");

    click(cx, "Claude quota 75% used");
    assert_seen(cx, &["Auto", "Use the system login"]);
    click(cx, "Use Claude · Claude-team");
    first.settle();
    assert_eq!(workspace.login_mode("global"), "Pinned:Claude-team");

    click(cx, "Claude quota 75% used");
    click(cx, "Auto");
    first.settle();
    assert_eq!(workspace.login_mode("global"), "Auto");
}

#[test]
fn a_saved_artifact_is_copied_and_never_overwrites() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let (project, downloads) = (folder.path().join("notes"), folder.path().join("downloads"));
    fs::create_dir_all(&project).expect("a project folder");
    fs::write(project.join("shot.png"), b"one").expect("a picture");
    let save = |name: &str| save_copy(&project, name, &downloads);
    assert_eq!(save("shot.png"), Ok(downloads.join("shot.png")));
    assert_eq!(save("shot.png"), Ok(downloads.join("shot (2).png")));
    assert_eq!(
        fs::read(downloads.join("shot (2).png")).expect("a copy"),
        b"one"
    );
    assert!(save("../secret").is_err());
    assert!(save("missing.png").is_err());
}

#[test]
fn a_phone_invite_shows_a_link_until_it_is_revoked() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());

    first.invite_phone();
    first.settle();
    let invite = first.devices().invite.expect("an invite");
    assert!(invite.link.starts_with("orbist://join?as=view&at="));
    assert_eq!(invite.minutes_left, Some(10));

    first.revoke_invites();
    first.settle();
    assert_eq!(first.devices().invite, None);
}

fn tick(shell: &Entity<Shell>, cx: &mut VisualTestContext, home: &Home) {
    home.settle();
    cx.update(|window, cx| shell.update(cx, |shell, cx| shell.tick(window, cx)));
    cx.run_until_parked();
}

fn question(folder: &Path, home: &Served) -> String {
    let notes = project(folder, home, "notes");
    assert!(LiveWorkspace::new(Rc::clone(home)).ask(&notes, "pair the phone"));
    home.seed(|engine| work::block(engine, "t1", "Which phone?"))
        .expect("a question");
    notes
}

fn replace_question(home: &Served) {
    home.seed(|engine| {
        desktop::answer(engine, "t1", "Which phone?", "office").expect("another view answered");
        work::block(engine, "t1", "Which account?").expect("a follow-up");
    });
}

fn assert_follow_up_waits(home: &Home) {
    let engine = home.coordinator();
    assert_eq!(
        desktop::decisions(&engine).expect("decisions"),
        [desktop::Decision {
            card: "t1".into(),
            update: "Which phone?".into(),
            answer: "office".into(),
        }]
    );
    assert_eq!(
        work::resumed(&engine, "t1").expect("resumes"),
        ["Which phone?"]
    );
    assert_eq!(
        work::blocked(&engine, "t1").expect("pending"),
        ["Which account?"]
    );
}

fn send_old_reply(cx: &mut TestAppContext, refresh: bool) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    question(folder.path(), &first);
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    click(cx, "t1: Which phone?");
    click(cx, "Your own answer");
    type_into(cx, "personal");
    replace_question(&first);
    if refresh {
        tick(&shell, cx, &first);
        assert_seen(cx, &["Which account?"]);
    }
    press(cx, "enter");
    tick(&shell, cx, &first);
    assert_follow_up_waits(&first);
    if !refresh {
        assert_eq!(
            shell.read_with(cx, |shell, _| shell.notice().map(str::to_owned)),
            Some("The service refused: answered".to_owned())
        );
    }
}

#[gpui::test]
fn stale_reply_cannot_overwrite_the_winner(cx: &mut TestAppContext) {
    send_old_reply(cx, false);
}

#[gpui::test]
fn refresh_cannot_retarget_a_typed_reply(cx: &mut TestAppContext) {
    send_old_reply(cx, true);
}

#[gpui::test]
fn a_project_draft_survives_service_loss_in_the_open_window(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let notes = project(folder.path(), &first, "notes");
    let client = Rc::clone(&first);
    let (shell, cx) = window(cx, &client);
    press(cx, "enter");
    type_into(cx, "global draft");
    activate(&shell, cx, &notes);
    type_into(cx, "index");
    client.settle();
    drop(first);
    tick(&shell, cx, &client);
    let stopped = "The Orbist service stopped. Reconnecting…";
    assert_seen(cx, &[stopped]);
    type_into(cx, " notes");
    press(cx, "enter");
    assert_eq!(shell.read_with(cx, Shell::composer_text), "index notes");

    let _service =
        orbist_headless::testing::Embedded::start(&folder.path().join("home"), Programs::none())
            .expect("restart the same home");
    tick(&shell, cx, &client);
    assert!(!common::seen(cx, stopped));
    assert_eq!(active(&shell, cx), notes);
    assert_eq!(shell.read_with(cx, Shell::composer_text), "index notes");
    let target = NavigationTarget::Project(ProjectId(1));
    assert_eq!(asks(&client, target), Vec::<String>::new());
    press(cx, "enter");
    client.settle();
    assert_eq!(asks(&client, target), ["index notes"]);
    assert_eq!(
        asks(&client, NavigationTarget::Global),
        Vec::<String>::new()
    );
    activate(&shell, cx, "global");
    assert_eq!(shell.read_with(cx, Shell::composer_text), "global draft");
}

#[gpui::test]
fn a_delayed_click_does_not_open_a_replacement_question(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    question(folder.path(), &first);
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    type_into(cx, "global draft");
    replace_question(&first);
    click(cx, "t1: Which phone?");
    tick(&shell, cx, &first);
    assert_follow_up_waits(&first);
    assert!(!common::seen(cx, "Which account?"));
    assert_eq!(active(&shell, cx), "global");
    assert_eq!(shell.read_with(cx, Shell::composer_text), "global draft");
    assert_eq!(common::overlay(&shell, cx), None);
}

#[test]
fn live_cards_follow_delivery_holds_and_installed_release() {
    use orbist_desktop::card::Chip;
    use orbist_domain::tasks::TaskId;
    use orbist_engine::execution::{self, Consent};

    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    let workspace = LiveWorkspace::new(Rc::clone(&first));
    assert!(workspace.ask("global", "ship the change"));
    assert!(workspace.ask("global", "check access"));
    first.settle();
    let notice = first.seed(|engine| {
        let task = TaskId("t1".into());
        work::grant(engine, "t1", "merge").expect("grant");
        work::propose_head(engine, &task, "author", "abc123").expect("head");
        work::record_verification(engine, &task, "abc123", true).expect("verified");
        work::record_check(engine, &task, "tests passed").expect("check");
        work::hold_spent(engine, &task).expect("spent");
        let operation = serde_json::from_value(serde_json::json!({
            "actor":"agent", "project":"global", "task":"t2", "attempt":"1",
            "step":"publish", "pin":"local", "selection":"", "action":"publish",
            "command_revision":1, "inputs":{}, "data_version":"v1", "scope":"local",
            "destination":"local", "policy_revision":1, "config_revision":1, "secrets":{}
        }))
        .expect("operation");
        let mut journal = desktop::Journal(engine);
        execution::hold(&mut journal, "t2", "effect", &operation, Consent::Withheld).expect("hold");
        execution::record_window(
            &mut journal,
            "a",
            "pool",
            execution::Window {
                observed_at: None,
                name: "daily".into(),
                remaining: 80,
                resets_at: 60,
            },
            0,
        )
        .expect("window");
        execution::select_account(&mut journal, "t2", "pool", "Pinned:a").expect("account");
        execution::cut_off(&mut journal, "t2", 10).expect("cut off");
        execution::next_turn(&mut journal, "t2", "checkpoint").expect("hold pool");
        installed_notice(engine)
    });
    first.show_upgrade(Some(&notice));
    let workspace = LiveWorkspace::new(Rc::clone(&first));
    let cards = workspace.deck("global");
    for (id, chip, text) in [
        ("merge/t1", Chip::Merge, "abc123"),
        ("evidence/t1", Chip::Note, "tests passed"),
        ("allowance/t1", Chip::Attention, "Allowance spent"),
        ("pool/t2", Chip::Attention, "pool on hold"),
        ("consent/t2", Chip::Secrets, "withheld"),
        ("upgrade/1.2.3", Chip::Note, "https://example.org/notes"),
    ] {
        let card = cards.iter().find(|c| c.id == id).expect(id);
        assert_eq!(card.chip, chip);
        assert!(card.lead.contains(text));
        assert!(matches!(
            card.actions[0].label.as_str(),
            "Acknowledge" | "Dismiss"
        ));
    }
    let urgent = cards
        .iter()
        .take_while(|c| c.chip != Chip::Merge)
        .collect::<Vec<_>>();
    for id in ["allowance/t1", "consent/t2", "pool/t2"] {
        assert!(urgent.iter().any(|card| card.id == id));
    }
    assert!(
        urgent
            .iter()
            .all(|c| matches!(c.chip, Chip::Attention | Chip::Secrets))
    );
    workspace
        .decide(cards.last().expect("upgrade"), "Dismiss", false)
        .expect("dismiss");
    assert!(
        workspace
            .deck("global")
            .iter()
            .all(|c| c.id != "upgrade/1.2.3")
    );
}

fn installed_notice(engine: &mut orbist_fleet::Coordinator) -> orbist_engine::execution::Upgrade {
    use orbist_engine::execution::{self, ReleaseChannel, Upgrade};
    use orbist_store::{Change, Record, Scope};

    let mut installed =
        execution::update_state(&desktop::Journal(engine), "desktop").expect("update state");
    installed.history.push(Upgrade {
        version: "1.2.3".into(),
        channel: ReleaseChannel::Stable,
        highlights: vec![],
        changes: 1,
        notes_url: "https://example.org/notes".into(),
    });
    engine
        .commit_with(
            None,
            &[Change::Put(Record {
                scope: Scope::Engine,
                key: "updates/machine/desktop".into(),
                updated_at: 1,
                value: serde_json::to_value(installed).expect("upgrade history"),
            })],
        )
        .expect("installed release");
    execution::whats_new(&desktop::Journal(engine), "desktop", "desktop")
        .expect("notice")
        .expect("upgrade")
}

fn active_steering_run(engine: &mut orbist_fleet::Coordinator) {
    seed_run(engine, desktop::RunState::Working, 0);
}

fn seed_run(engine: &mut orbist_fleet::Coordinator, state: desktop::RunState, ended: u64) {
    use orbist_store::{Change, Record, Scope};
    let run = desktop::Run {
        task: "t1".into(),
        state,
        started: 42,
        ended,
        provider: "claude".into(),
        account: String::new(),
        detail: String::new(),
        directory: std::path::PathBuf::new(),
    };
    engine
        .commit_with(
            None,
            &[Change::Put(Record {
                scope: Scope::Engine,
                key: "desktop/run/t1".into(),
                value: serde_json::to_value(run).expect("run"),
                updated_at: 0,
            })],
        )
        .expect("active run");
}

#[test]
fn desktop_steering_replays_once_across_partition_and_restart() {
    use orbist_domain::tasks::TaskId;
    use orbist_headless::testing::Embedded;

    let folder = tempfile::tempdir().expect("temporary home");
    let directory = folder.path().join("home");
    let first = home(folder.path());
    let client = Rc::clone(&first);
    assert!(LiveWorkspace::new(client.clone()).ask("global", "review the patch"));
    client.settle();
    first.seed(active_steering_run);
    let workspace = LiveWorkspace::new(client);
    let target = workspace.steer_target("t1").expect("active target");
    assert!(workspace.steer("t2", target, "wrong task").is_err());
    drop(first);
    workspace
        .steer("t1", target, "check ordering")
        .expect("queue while offline");
    assert_eq!(workspace.steer_status("t1"), Some("Queued"));
    drop(workspace);
    let outbox = directory.join("outbox.json");
    let replay = fs::read(&outbox).expect("durable message");
    {
        let service = Embedded::start(&directory, Programs::none()).expect("restart recipient");
        service
            .run(active_steering_run)
            .expect("same attempt resumes");
        let client = Home::connect(&directory, &directory).expect("reconnect");
        client.settle();
        assert_eq!(
            LiveWorkspace::new(client).steer_status("t1"),
            Some("Delivered")
        );
    }
    fs::write(outbox, replay).expect("simulate lost acknowledgement");
    let restarted = home(folder.path());
    restarted.seed(|engine| {
        let task = TaskId("t1".into());
        assert_eq!(
            work::pending(engine, &task).expect("pending"),
            Vec::<orbist_protocol::Steering>::new()
        );
        assert_eq!(
            work::inbox(&desktop::Journal(engine), &task).expect("inbox"),
            ["check ordering"]
        );
    });
}

#[gpui::test]
fn record_steer_keeps_focus_after_shift_and_sends_the_whole_message(cx: &mut TestAppContext) {
    use orbist_desktop::session::Stage;
    use orbist_domain::tasks::TaskId;

    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    assert!(LiveWorkspace::new(Rc::clone(&first)).ask("global", "review the patch"));
    first.settle();
    first.seed(active_steering_run);
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(Stage::Record("t1".into()), window, cx);
        });
    });
    click(cx, "Message to crewmate");
    cx.simulate_modifiers_change(gpui::Modifiers::shift());
    type_into(cx, "R");
    cx.simulate_modifiers_change(gpui::Modifiers::none());
    type_into(cx, "eview step 2");
    press(cx, "enter");
    tick(&shell, cx, &first);
    assert_seen(cx, &["Delivered"]);
    first.seed(|engine| {
        let task = TaskId("t1".into());
        assert_eq!(
            work::inbox(&desktop::Journal(engine), &task).expect("inbox"),
            ["Review step 2"]
        );
    });
}

#[gpui::test]
#[allow(clippy::too_many_lines)]
fn live_check_process_cleans_only_matching_scope_and_heavy_allowlist_enforced(
    cx: &mut TestAppContext,
) {
    use orbist_engine::desktop::HostProcesses;
    use orbist_fleet::{Identity, Job, Processes, register_job};
    use std::process::Command;

    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());

    assert!(
        first
            .run_heavy("heavy", "echo ok", Some("h0".into()))
            .is_err()
    );
    first
        .set_heavy_config(
            vec!["echo ok".into()],
            None,
            Some("echo hook-note && exit 1".into()),
        )
        .expect("save heavy config");
    assert!(
        first
            .run_heavy("heavy", "echo ok; whoami", Some("h1".into()))
            .is_err()
    );
    let report = first
        .run_heavy("heavy", "echo ok", Some("h2".into()))
        .expect("allowed heavy run");
    assert!(report.ran.as_ref().is_some_and(|ran| ran.succeeded));
    assert_eq!(report.hook_failure.as_deref(), Some("hook-note"));
    first.settle();

    let mut target = Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("spawn target");
    let mut unrelated = Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("spawn unrelated");
    let mut other_scope = Command::new("sleep")
        .arg("61")
        .spawn()
        .expect("spawn other scope");

    let target_pid = target.id();
    let unrelated_pid = unrelated.id();
    let other_pid = other_scope.id();
    let processes = HostProcesses;
    let target_identity = processes.identity(target_pid).expect("target identity");
    let other_identity = processes.identity(other_pid).expect("other identity");
    let stale_identity = Identity {
        started: target_identity.started.wrapping_add(777),
        command: "unrelated-job".to_owned(),
    };
    let target_name = format!("{} ({target_pid})", target_identity.command);

    first.seed(move |engine| {
        register_job(
            &mut desktop::Journal(engine),
            &Job {
                pid: target_pid,
                identity: target_identity,
                scope: "scope-live".to_owned(),
            },
        )
        .expect("register target");
        register_job(
            &mut desktop::Journal(engine),
            &Job {
                pid: unrelated_pid,
                identity: stale_identity,
                scope: "scope-live".to_owned(),
            },
        )
        .expect("register stale");
        register_job(
            &mut desktop::Journal(engine),
            &Job {
                pid: other_pid,
                identity: other_identity,
                scope: "scope-other".to_owned(),
            },
        )
        .expect("register other");
    });

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_settings(SettingsTab::Automation, window, cx);
        });
    });
    cx.run_until_parked();
    assert_seen(
        cx,
        &[
            "Allowed commands: echo ok",
            "echo ok: Hook: hook-note",
            &format!("{target_name}: Check"),
        ],
    );
    click(cx, &format!("{target_name}: Check"));
    first.settle();

    target.wait().ok();
    assert!(unrelated.try_wait().expect("unrelated status").is_none());
    assert!(other_scope.try_wait().expect("other status").is_none());
    unrelated.kill().ok();
    unrelated.wait().ok();
    other_scope.kill().ok();
    other_scope.wait().ok();
}

#[gpui::test]
fn media_providers_configure_directly_without_an_account_and_withdraw(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    assert!(matches!(first.intelligence().accounts.as_slice(), []));

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(2400.)));
    common::show_settings(&shell, cx, SettingsTab::Models);
    assert_seen(cx, &["Web search: Not set", "Helper: Image generation"]);

    click(cx, "Web search: Add search service");
    click(cx, "Service name");
    type_into(cx, "brave");
    click(cx, "Endpoint URL (optional)");
    type_into(cx, "https://search.example/v1");
    click(cx, "API key (optional)");
    type_into(cx, "sk-desktop-search-key");
    click(cx, "Save search service");
    tick(&shell, cx, &first);
    assert_seen(cx, &["Web search: brave", "Web search: Withdraw"]);

    first.set_model(orbist_desktop::sources::ModelSlot::Image, "gpt-image-1");
    first.settle();
    tick(&shell, cx, &first);
    assert_seen(cx, &["Image generation: Withdraw"]);

    first.seed(|engine| {
        let journal = &mut desktop::Journal(engine);
        spend(journal, "brave", "q1", 1).expect("search usage");
        spend(journal, "openai", "i1", 1).expect("image usage");
    });
    let models = first.models();
    assert_eq!(models.web_search, "brave");
    assert_eq!(models.web_search_uses, 1);
    assert!(models.web_search_active);
    assert_eq!(models.image, "gpt-image-1");
    assert_eq!(models.image_uses, 1);
    assert!(models.image_active);

    first
        .withdraw_media_provider(orbist_protocol::MediaKind::Image)
        .expect("image provider withdrawn");
    tick(&shell, cx, &first);
    click(cx, "Web search: Withdraw");
    tick(&shell, cx, &first);

    let withdrawn = first.models();
    assert_eq!(withdrawn.web_search, "Withdrawn");
    assert!(!withdrawn.web_search_active);
    assert_eq!(withdrawn.image, "Withdrawn");
    assert!(!withdrawn.image_active);

    drop(shell);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    drop(first);
    let reopened = home(folder.path());
    let persisted = reopened.models();
    assert_eq!(persisted.web_search, "Withdrawn");
    assert!(!persisted.web_search_active);
    assert_eq!(persisted.image, "Withdrawn");
    assert!(!persisted.image_active);
}

#[gpui::test]
fn keyboard_preferences_survive_restart(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    {
        let first = home(folder.path());
        let (shell, cx) = window(cx, &first);
        press(cx, "enter");
        type_into(cx, "remember this");
        press(cx, "enter");
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell
                    .record_key(Command::Search, "alt-y", window, cx)
                    .expect("unused");
                shell.remove_key(Command::Board, window, cx);
                shell
                    .record_key(Command::Cards, "alt-u", window, cx)
                    .expect("unused");
                shell
                    .reset_key(Command::Cards, window, cx)
                    .expect("free default");
                assert_eq!(
                    shell.record_key(
                        Command::Search,
                        Command::Cards.default_keystroke(),
                        window,
                        cx
                    ),
                    Err(Command::Cards)
                );
            });
        });
        first.settle();
        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    cx.run_until_parked();
    let again = home(folder.path());
    let (shell, cx) = window(cx, &again);
    type_into(cx, "draft");
    press(cx, "up");
    assert_eq!(shell.read_with(cx, Shell::composer_text), "remember this");
    press(cx, "down");
    assert_eq!(shell.read_with(cx, Shell::composer_text), "draft");
    press(cx, Command::Search.default_keystroke());
    assert_eq!(common::overlay(&shell, cx), None);
    press(cx, "alt-y");
    assert_eq!(
        common::overlay(&shell, cx),
        Some(orbist_desktop::session::Overlay::Search)
    );
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.keymap().keystroke(Command::Board), None);
        assert!(!shell.keymap().changed(Command::Cards));
    });
}

#[gpui::test]
fn refresh_reads_the_connected_codex_window(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().expect("temporary home");
    let program = folder.path().join("codex");
    let reset = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs()
        + 7200;
    let script = r#"#!/bin/sh
if [ "$1" = --version ]; then echo "codex 2"; exit 0; fi
while read -r line; do
  case "$line" in
    *account/rateLimits/read*) echo '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":73,"windowDurationMins":300,"resetsAt":RESET}}}}' ;;
    *model/list*) echo '{"id":3,"result":{"data":[{"id":"current","model":"current"}]}}' ;;
    *initialized*) ;;
    *initialize*) echo '{"id":1,"result":{}}' ;;
  esac
done
"#;
    fs::write(&program, script.replace("RESET", &reset.to_string())).expect("write CLI");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
    let first = Served::new(
        folder.path(),
        Programs::confined(folder.path(), folder.path()),
    );
    signed_in(&first, &[Harness::Codex]);
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Intelligence);
    assert_seen(cx, &["Codex · Codex-team quota unknown"]);
    click(cx, "Refresh");
    first.settle();
    let board = first.intelligence();
    assert!(board.as_of.ends_with(" UTC"), "{board:?}");
    assert_eq!(board.accounts[0].used, Some(73));
    assert_eq!(board.accounts[0].expected, Some(60));
    assert!(board.accounts[0].behind());
}

#[gpui::test]
fn usage_labels_reported_estimated_and_unknown_receipt_costs_separately(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let day = 86_400_000;
    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970")
            .as_millis(),
    )
    .expect("a time");
    let today = now / day * day;
    first.seed(move |engine| {
        let journal = &mut desktop::Journal(engine);
        spend_reported_at(journal, "pro", "reported-task", 500_000, 1_250_000, today)
            .expect("reported charge");
        set_price(journal, "priced", 4_000_000).expect("a price");
        spend_at(journal, "priced", "estimated-task", 500_000, today).expect("estimated charge");
        spend_at(journal, "free", "unpriced-task", 100_000, today).expect("unpriced charge");
    });

    let board = first.usage(30, 0);
    assert_eq!(board.total.cost, "$3.25");
    assert_eq!(board.total.cost_kind, CostKind::Estimated);

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Usage);
    click(cx, "Show usage as: Cost");
    assert_seen(
        cx,
        &[
            "Spent: $3.25, estimated in 30 days",
            "pro: $1.25, reported",
            "priced: $2.00, estimated",
            "free: —",
            "reported-task: $1.25, reported",
            "estimated-task: $2.00, estimated",
            "unpriced-task: —",
        ],
    );
    assert!(!common::seen(cx, "Spent: $3.25, reported in 30 days"));
    assert!(!common::seen(cx, "pro: $1.25, estimated"));
    assert!(!common::seen(cx, "priced: $2.00, reported"));
    assert!(!common::seen(cx, "reported-task: $1.25, estimated"));
    assert!(!common::seen(cx, "estimated-task: $2.00, reported"));
    assert!(!common::seen(cx, "unpriced-task: —, reported"));
    assert!(!common::seen(cx, "unpriced-task: —, estimated"));
}

#[gpui::test]
fn usage_totals_stay_reported_when_all_receipts_are_provider_reported(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let day = 86_400_000;
    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970")
            .as_millis(),
    )
    .expect("a time");
    let today = now / day * day;
    first.seed(move |engine| {
        let journal = &mut desktop::Journal(engine);
        spend_reported_at(journal, "pro", "reported-one", 400_000, 1_250_000, today)
            .expect("first reported charge");
        spend_reported_at(journal, "pro", "reported-two", 200_000, 750_000, today)
            .expect("second reported charge");
    });

    let board = first.usage(30, 0);
    assert_eq!(board.total.cost, "$2.00");
    assert_eq!(board.total.cost_kind, CostKind::Reported);
    assert!(
        board
            .recent
            .iter()
            .all(|task| task.amount.cost_kind == CostKind::Reported)
    );

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Usage);
    click(cx, "Show usage as: Cost");
    assert_seen(
        cx,
        &[
            "Spent: $2.00, reported in 30 days",
            "Per task: $1.00, reported",
            "pro: $2.00, reported",
            "reported-one: $1.25, reported",
            "reported-two: $0.75, reported",
        ],
    );
    assert!(!common::seen(cx, "Spent: $2.00, estimated in 30 days"));
    assert!(!common::seen(cx, "Per task: $1.00, estimated"));
    assert!(!common::seen(cx, "pro: $2.00, estimated"));
    assert!(!common::seen(cx, "reported-one: $1.25, estimated"));
    assert!(!common::seen(cx, "reported-two: $0.75, estimated"));
}

#[gpui::test]
fn live_route_preview_keeps_upstream_and_provider_mode_persists(cx: &mut TestAppContext) {
    use orbist_engine::execution::{
        RouteJob, RouteOption, Withdrawal, add_route_option, keep_route_job, withdraw_account,
    };
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    signed_in(&first, &[Harness::Claude, Harness::Codex]);
    first.seed(|engine| {
        let journal = &mut desktop::Journal(engine);
        for (account, model, local) in [
            ("disabled", "retired", true),
            ("Claude-team", "local-model", true),
            ("Codex-team", "baseline", false),
        ] {
            add_route_option(
                journal,
                RouteOption {
                    account: account.into(),
                    model: model.into(),
                    local,
                },
            )
            .expect("option");
        }
        withdraw_account(journal, "disabled", Withdrawal::Disabled).expect("disabled");
        keep_route_job(
            journal,
            "route-1",
            &RouteJob {
                mode: "Active".into(),
                level: "high".into(),
                stage: "build".into(),
                budget: Some(500),
                estimate: 10,
            },
        )
        .expect("route");
    });
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(2400.)));
    common::show_settings(&shell, cx, SettingsTab::Intelligence);
    click(cx, "Claude placement: One at a time");
    first.settle();
    assert_eq!(
        first.intelligence().provider_modes.get("Claude"),
        Some(&true)
    );
    common::show_settings(&shell, cx, SettingsTab::Routing);
    assert_seen(
        cx,
        &[
            "Model: local-model",
            "Account: Claude-team",
            "Allowance: Known",
            "Skipped: disabled",
            "Waiting: No",
        ],
    );
    click(cx, "Routing mode: Preview");
    first.settle();
    common::show_settings(&shell, cx, SettingsTab::Models);
    assert_seen(
        cx,
        &[
            "Model: baseline",
            "Account: Codex-team",
            "Allowance: Unknown",
            "Preview: local-model · Claude-team",
            "Tier: high · build",
        ],
    );
    let before = first.models();
    assert_eq!(before.routing_mode, 1);
    assert_eq!(before.route, first.models().route);
    assert!(
        before
            .tasks
            .iter()
            .all(|row| !row.model.is_empty() && !row.reasoning.is_empty())
    );
    click(cx, "Routing mode: Upstream");
    first.settle();
    assert_eq!(first.models().routing_mode, 2);
    assert!(
        first
            .models()
            .route
            .iter()
            .all(|(name, _)| name != "Preview")
    );
}

#[gpui::test]
fn live_devices_and_models_name_each_independent_hold(cx: &mut TestAppContext) {
    use orbist_store::{Change, Record, Scope};
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(2400.)));
    for (reason, constraint) in [
        ("Offline. Reconnect the worker.", "Availability"),
        ("The project folder is unavailable.", "Locality"),
        ("no sign-in for this account", "Capability"),
        ("Account exhausted. No eligible sibling.", "Quota"),
        ("over budget", "Policy"),
        ("All worker slots are reserved.", "Capacity"),
    ] {
        first.seed(move |engine| {
            let run = desktop::Run {
                task: "one".into(),
                state: desktop::RunState::Failed,
                detail: reason.into(),
                account: String::new(),
                provider: String::new(),
                directory: Path::new("").into(),
                started: 1,
                ended: 2,
            };
            engine
                .commit_with(
                    None,
                    &[Change::Put(Record {
                        scope: Scope::Engine,
                        key: "desktop/run/one".into(),
                        value: serde_json::to_value(run).expect("run"),
                        updated_at: 0,
                    })],
                )
                .expect("hold");
        });
        common::show_settings(&shell, cx, SettingsTab::Devices);
        assert_seen(cx, &[&format!("one · {constraint}: {reason}")]);
        common::show_settings(&shell, cx, SettingsTab::Routing);
        assert_seen(
            cx,
            &[
                &format!("Constraint: {constraint}"),
                &format!("Waiting: {reason}"),
            ],
        );
    }
}

#[gpui::test]
fn workspaces_isolate_global_search_and_projects_expose_live_fields(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let repo_one = folder.path().join("alpha-one");
    let repo_two = folder.path().join("alpha-two");
    let repo_moved = folder.path().join("moved-two");
    fs::create_dir_all(&repo_one).expect("repo one dir");
    fs::create_dir_all(&repo_two).expect("repo two dir");
    for (dir, branch, remote) in [
        (&repo_one, "main", "https://example.invalid/one.git"),
        (&repo_two, "feat/live", "https://example.invalid/two.git"),
    ] {
        assert!(
            std::process::Command::new("git")
                .args(["init", "-b", branch])
                .current_dir(dir)
                .status()
                .expect("git init")
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["config", "user.email", "t@orbist.invalid"])
                .current_dir(dir)
                .status()
                .expect("git config")
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["config", "user.name", "Test"])
                .current_dir(dir)
                .status()
                .expect("git config")
                .success()
        );
        fs::write(dir.join("README.md"), "# R\n").expect("readme");
        assert!(
            std::process::Command::new("git")
                .args(["add", "README.md"])
                .current_dir(dir)
                .status()
                .expect("git add")
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-m", "init"])
                .current_dir(dir)
                .status()
                .expect("git commit")
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["remote", "add", "origin", remote])
                .current_dir(dir)
                .status()
                .expect("git remote")
                .success()
        );
    }

    first
        .add_project(&folder.path().join("alpha-one").to_string_lossy(), "Multi")
        .expect("project added");
    first.settle();
    first
        .add_repository(0, &repo_two.to_string_lossy())
        .expect("add repo");
    first.settle();
    first.select_repository(0, 1);
    first.change_project(
        0,
        &orbist_desktop::sources::ProjectChange::Priority("High".into()),
    );
    first.settle();
    let settings = first.projects();
    assert_eq!(settings[0].project.repositories.len(), 2);
    assert_eq!(settings[0].priority, "High");
    assert_eq!(settings[0].working_branch, "feat/live");
    assert!(settings[0].remote.contains("two.git"));

    first
        .move_repository(0, 1, &repo_moved.to_string_lossy())
        .expect("move repo");
    first.settle();
    assert!(repo_moved.join("README.md").is_file());
    first.remove_repository(0, 1).expect("remove repo");
    first.settle();
    assert_eq!(first.projects()[0].project.repositories.len(), 1);

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    assert!(LiveWorkspace::new(Rc::clone(&first)).ask("global", "find default needle"));
    first.create_workspace("isolated").expect("create ws");
    first.switch_workspace("isolated").expect("switch ws");
    tick(&shell, cx, &first);

    let found_isolated =
        orbist_desktop::search::search(&LiveWorkspace::new(Rc::clone(&first)), "global", "needle");
    assert_eq!(found_isolated, []);

    first.switch_workspace("default").expect("switch back");
    first.settle();
    let found_default =
        orbist_desktop::search::search(&LiveWorkspace::new(Rc::clone(&first)), "global", "needle");
    assert_ne!(found_default, []);
}

#[gpui::test]
fn live_knowledge_stage_and_artifact_viewer_render_stored_data(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let proj_dir = folder.path().join("notes");
    fs::create_dir_all(&proj_dir).expect("proj dir");
    first
        .add_project(&proj_dir.to_string_lossy(), "Research notes")
        .expect("project added");
    first.settle();
    let src_file = proj_dir.join("guide.md");
    fs::write(&src_file, "Keep entries concise.").expect("guide");
    let ws = LiveWorkspace::new(Rc::clone(&first));
    ws.save_knowledge(
        "k-live",
        "research",
        orbist_protocol::KnowledgeKind::Finding,
        "Keep entries concise",
        &src_file.to_string_lossy(),
    )
    .expect("save knowledge");
    first.settle();

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    tick(&shell, cx, &first);
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(orbist_desktop::session::Stage::Knowledge, window, cx);
        });
    });
    assert_seen(cx, &["Keep entries concise", "Collection research: On"]);

    let img = proj_dir.join("diagram.png");
    let mut png = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    png.extend_from_slice(&320u32.to_be_bytes());
    png.extend_from_slice(&200u32.to_be_bytes());
    png.resize(32, 0);
    fs::write(&img, &png).expect("png");
    assert!(LiveWorkspace::new(Rc::clone(&first)).ask("project/1", "build diagram"));
    first.settle();
    let tasks = asks(&first, NavigationTarget::Project(ProjectId(1)));
    assert_ne!(tasks, Vec::<String>::new());
    let share_dir = proj_dir.clone();
    first.seed(move |engine| {
        let task = work::tasks(engine, NavigationTarget::Project(ProjectId(1)))
            .expect("tasks")
            .into_iter()
            .next()
            .expect("task");
        work::share_file(engine, &task.id, &share_dir, "diagram.png").expect("share");
    });
}

#[gpui::test]
fn living_spec_instructions_recall_and_suggestions_roundtrip_in_live_ui(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let proj_dir = folder.path().join("ctx");
    fs::create_dir_all(&proj_dir).expect("proj dir");
    first
        .add_project(&proj_dir.to_string_lossy(), "Context test")
        .expect("project added");
    first.settle();
    first.change_project(
        0,
        &orbist_desktop::sources::ProjectChange::SpecPath("spec/living.md".into()),
    );
    first
        .save_instructions(0, "Shared rule here", "Private rule here")
        .expect("save instructions");
    first.settle();
    first.seed(|engine| {
        work::remember(
            engine,
            ProjectId(1),
            "Keep data local",
            "User picked local store",
        )
        .expect("remember");
        work::set_preference_learning(engine, true).expect("enable learning");
        work::note_correction(engine, ProjectId(1), "use sentence case", "tab 1").expect("c1");
        work::note_correction(engine, ProjectId(1), "use sentence case", "tab 2").expect("c2");
    });

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    tick(&shell, cx, &first);
    let projects = first.projects();
    assert_eq!(projects[0].spec, "spec/living.md");
    assert_eq!(projects[0].shared_instructions, "Shared rule here");
    assert_eq!(projects[0].private_instructions, "Private rule here");
    assert_ne!(first.suggestions(), []);

    first.approve_suggestion(
        1,
        "preference",
        "use sentence case",
        None,
        false,
        "r-live-1",
    );
    first.settle();
    assert_eq!(first.active_preferences().len(), 1);
    first.promote_preference("r-live-1");
    first.settle();
    assert!(first.active_preferences()[0].personal);
    first.undo_preference("r-live-1");
    first.settle();
    assert_eq!(first.active_preferences(), []);
}

#[gpui::test]
fn live_task_browser_returns_control_to_the_agent(cx: &mut TestAppContext) {
    use orbist_desktop::session::Stage;
    use orbist_protocol::local::BrowserAction;
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let workspace = LiveWorkspace::new(Rc::clone(&first));
    assert!(workspace.ask("global", "Check mail"));
    first.settle();
    let task = work::tasks(&first.coordinator(), NavigationTarget::Global).expect("tasks")[0]
        .id
        .0
        .clone();
    let endpoint = first
        .service
        .browser_endpoint(task.clone())
        .expect("CDP pipe");
    let (shell, cx) = window(cx, &first);
    if shell.read_with(cx, |shell, _| shell.session().in_first_run()) {
        press(cx, "enter");
    }
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(Stage::Record(task.clone()), window, cx);
        });
    });
    press(cx, "7");
    assert_seen(cx, &["Grant site", "Open URL"]);
    press(cx, &common::primary_key("l"));
    type_into(cx, "https://example.test");
    click(cx, "Grant site");
    click(cx, "Open URL");
    click(cx, "Take control");
    click(cx, "Name");
    press(cx, &common::primary_key("l"));
    type_into(cx, "captain");
    click(cx, "Type into page");
    click(cx, "Return control");
    assert_seen(cx, &["Take control"]);
    let page = first
        .browser(&task, BrowserAction::AgentInput("continued".into()))
        .expect("live service")
        .expect("agent input");
    assert!(!page.held);
    click(cx, "Revoke site");
    assert!(!common::seen(cx, "Take control"));
    assert_eq!(
        endpoint.join().expect("CDP endpoint"),
        ["captain", "continued"]
    );
}

#[test]
fn devices_pause_blocks_queued_work_after_restart() {
    use orbist_desktop::flows::{Enrollment, Profile, Workload};
    let folder = tempfile::tempdir().expect("machine home");
    {
        let first = home(folder.path());
        let mut enrollment = Enrollment::default();
        enrollment.request(Profile::Worker);
        enrollment.authorize();
        first.set_enrollment(Some(enrollment));
        first
            .set_limit(None, "RAM (MiB)", "512")
            .expect("apply RAM");
        first.set_preset(Workload::Paused);
        assert_eq!(first.devices().placement.chosen, Some(Workload::Paused));
    }
    let again = home(folder.path());
    let board = again.devices();
    assert_eq!(board.placement.active(), Workload::Paused);
    assert_eq!(
        board.enrollment.and_then(|e| e.chosen),
        Some(Profile::Worker)
    );
    assert_eq!(board.policies[0].2.limits()[1].1.as_deref(), Some("512"));
    let data = folder.path().to_owned();
    again.seed(move |coordinator| {
        desktop::queue_run(coordinator, "paused-launch").expect("queue");
        let orders = desktop::prepare_runs(
            coordinator,
            desktop::Setup {
                data: &data,
                programs: &Programs::none(),
            },
        )
        .expect("prepare");
        assert!(orders.is_empty());
        assert!(
            desktop::runs(coordinator)
                .expect("runs")
                .iter()
                .any(|r| r.task == "paused-launch"
                    && r.state == desktop::RunState::Waiting
                    && r.detail == "paused")
        );
    });
}

#[test]
fn custom_api_reuses_a_vault_key_only_for_its_reviewed_base() {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("loopback");
    let base = format!("http://{}/v1", listener.local_addr().expect("address"));
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("request");
            let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
            assert_eq!(lines.next().as_deref(), Some("GET /v1/models HTTP/1.1"));
            assert!(
                lines
                    .take_while(|line| !line.is_empty())
                    .any(|line| line.eq_ignore_ascii_case("Authorization: Bearer planted-api-key"))
            );
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .expect("reply");
        }
    });
    let folder = tempfile::tempdir().expect("home");
    let first = home(folder.path());
    first
        .custom_endpoint(&base, "planted-api-key".into())
        .expect("connect");
    drop(first);
    let second = home(folder.path());
    assert!(
        second
            .custom_endpoint(&format!("{base}/changed"), String::new())
            .is_err()
    );
    second.custom_endpoint(&base, String::new()).expect("reuse");
    server.join().expect("models requests");
    second.settle();
    assert_eq!(second.intelligence().accounts.len(), 1);
    assert_eq!(second.intelligence().accounts[0].method, "Custom endpoint");
    assert!(!format!("{:?}", second.secrets()).contains("planted-api-key"));
}

fn assert_vault_after_restart(reopened: &Home, folder: &Path) {
    reopened.check_keyring();
    reopened
        .check_secret("DEPLOY_KEY")
        .expect("authorized child");
    assert!(reopened.secrets().scopes[0].contains("/bin/sh test"));
    let export = fs::read_to_string(reopened.export_history().expect("private export"))
        .expect("read export");
    assert!(export.contains("DEPLOY_KEY") && !export.contains("sk-never-stored"));
    reopened.delete_history();
    assert_eq!(reopened.secrets().scopes, [] as [String; 0]);
    let stored = fs::read(folder.join("home/orbist.redb")).expect("a stored home");
    assert!(
        !stored
            .windows(b"sk-never-stored".len())
            .any(|window| window == b"sk-never-stored")
    );
}

struct TestRecording(orbist_protocol::Capture);

impl orbist_desktop::audio::local::Recording for TestRecording {
    fn failed(&mut self) -> bool {
        false
    }
    fn finish(self: Box<Self>, _: &Path) -> Result<orbist_protocol::Capture, &'static str> {
        Ok(self.0)
    }
}

#[gpui::test]
fn recorded_ask_survives_restart(cx: &mut TestAppContext) {
    use orbist_protocol::Capture;
    let folder = tempfile::tempdir().expect("home");
    {
        let first = home(folder.path());
        let (shell, cx) = window(cx, &first);
        press(cx, "enter");
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.begin_recording(Err(orbist_desktop::audio::local::MIC_ERROR), cx);
            });
        });
        assert_seen(cx, &[orbist_desktop::audio::local::MIC_ERROR]);
        for (capture, abandon) in [
            (Capture::Spoken("discard".into()), true),
            (Capture::Silence, false),
            (Capture::Spoken(" ".into()), false),
            (
                Capture::FailedTranscription {
                    partial: "check".into(),
                },
                false,
            ),
            (Capture::Spoken("the notes".into()), false),
        ] {
            cx.update(|_, cx| {
                shell.update(cx, |shell, cx| {
                    shell.begin_recording(Ok(Box::new(TestRecording(capture))), cx);
                });
            });
            cx.run_until_parked();
            assert_seen(cx, &["Abandon recording, Alt+B", "Accept recording, Alt+M"]);
            click(
                cx,
                if abandon {
                    "Abandon recording, Alt+B"
                } else {
                    "Accept recording, Alt+M"
                },
            );
            first.settle();
            assert_eq!(asks(&first, NavigationTarget::Global), Vec::<String>::new());
        }
        assert_eq!(shell.read_with(cx, Shell::composer_text), "check the notes");
        press(cx, "enter");
        first.settle();
        assert_eq!(asks(&first, NavigationTarget::Global), ["check the notes"]);
        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    cx.run_until_parked();
    assert_eq!(
        asks(&home(folder.path()), NavigationTarget::Global),
        ["check the notes"]
    );
}

#[gpui::test]
fn host_device_login_and_account_menu_persist(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().expect("home");
    let bin = folder.path().join("bin");
    fs::create_dir_all(&bin).expect("bin");
    for name in ["claude", "codex"] {
        let path = bin.join(name);
        fs::write(
            &path,
            r#"#!/bin/sh
case "$*" in
    --version) echo 1.2.3 ;;
    "auth login --claudeai"|"login --device-auth")
        [ "$BROWSER" = true ] || exit 1
        echo "https://auth.openai.com/codex/device"
        echo "Enter this one-time code: ABCD-1234"
        echo "access_token=planted-login-token" >&2
        echo planted-login-token > "$HOME/login"
        ;;
    "auth status --json") [ -f "$HOME/login" ] && echo '{"loggedIn":true}' ;;
    "login status") [ -f "$HOME/login" ] ;;
    *) exit 1 ;;
esac
"#,
        )
        .expect("fake login");
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("executable");
    }
    let live = Served::new(folder.path(), Programs::confined(&bin, folder.path()));
    let (shell, cx) = window(cx, &live);
    press(cx, "enter");
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(2400.)));
    for name in ["Claude", "Codex"] {
        common::show_settings(&shell, cx, SettingsTab::Intelligence);
        click(cx, &format!("Add account: {name}"));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            live.settle();
            let board = live.intelligence();
            assert!(!format!("{board:?}").contains("planted-login-token"));
            if board.accounts.iter().any(|a| a.provider == name)
                && board.starting.is_none()
                && board.sign_ins.iter().any(|login| {
                    login.provider.eq_ignore_ascii_case(name)
                        && login.state == orbist_protocol::AccountSignInState::SignedIn
                })
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{name} login timed out"
            );
            std::thread::yield_now();
        }
        common::show_settings(&shell, cx, SettingsTab::Intelligence);
        click(cx, "Done");
        live.settle();
    }
    for (id, field, value) in [
        ("claude-1", "Rename", "Primary"),
        ("Primary", "Share account", "alpha,beta"),
    ] {
        common::show_settings(&shell, cx, SettingsTab::Intelligence);
        click(cx, &format!("Claude · {id}: More"));
        click(cx, &format!("Claude · {id}: {field}"));
        click(cx, field);
        type_into(cx, value);
        click(cx, "Save");
        live.settle();
    }
    let board = live.intelligence();
    assert!(
        board
            .accounts
            .iter()
            .any(|a| a.name == "Primary" && a.method.contains("workspaces alpha,beta"))
    );
    assert_eq!(shell.read_with(cx, Shell::composer_text), "");
    live.seed(|home| {
        orbist_engine::execution::reset_allowance(&mut desktop::Journal(home), "claude-1", 2)
            .expect("fresh allowance");
    });
    live.admit_shared_run("claude-1", "alpha", "run-1")
        .expect("first workspace");
    live.admit_shared_run("claude-1", "beta", "run-1")
        .expect("second workspace");
    assert!(live.admit_shared_run("claude-1", "beta", "run-2").is_err());
}

#[gpui::test]
fn pi_cancel_keeps_vault_empty_and_grok_connects_as_pi(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("home");
    let live = home(folder.path());
    let (shell, cx) = window(cx, &live);
    press(cx, "enter");
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(2400.)));
    common::show_settings(&shell, cx, SettingsTab::Intelligence);
    click(cx, "Add account: Pi");
    click(cx, "API key");
    type_into(cx, "planted-key");
    click(cx, "Cancel");
    assert_eq!(live.intelligence().accounts.len(), 0);
    click(cx, "Add account: Pi");
    click(cx, "Grok");
    click(cx, "API key");
    type_into(cx, "planted-grok-key");
    click(cx, "Connect");
    live.settle();
    let board = live.intelligence();
    assert_eq!(board.accounts[0].provider, "Pi");
    assert!(!format!("{board:?}").contains("planted"));
}

#[gpui::test]
fn completion_card_opens_automatically_and_notification_focuses_it(cx: &mut TestAppContext) {
    use orbist_desktop::session::Overlay;
    use orbist_store::{Change, Record, Scope};

    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    type_into(cx, "Summarize the release notes");
    press(cx, "enter");

    let posted = Rc::new(RefCell::new(Vec::new()));
    let clicks = Rc::new(RefCell::new(Vec::new()));
    cx.update(|window, cx| {
        let (posted, clicks) = (Rc::clone(&posted), Rc::clone(&clicks));
        shell.update(cx, |shell, cx| {
            shell.watch_notices(
                |_| {},
                move |notice| posted.borrow_mut().push(notice.clone()),
                move || clicks.borrow_mut().pop(),
                window,
                cx,
            );
        });
    });

    first.seed(|engine| {
        let run = desktop::Run {
            task: "t1".into(),
            state: desktop::RunState::Done,
            detail: "Release notes summarized https://example.com/notes".into(),
            account: "acct".into(),
            provider: "claude".into(),
            directory: Path::new("").into(),
            started: 1,
            ended: 2,
        };
        engine
            .commit_with(
                None,
                &[Change::Put(Record {
                    scope: Scope::Engine,
                    key: "desktop/run/t1".into(),
                    value: serde_json::to_value(run).expect("run"),
                    updated_at: 0,
                })],
            )
            .expect("seed done run");
    });

    for _ in 0..3 {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    }
    let announced: Vec<_> = posted
        .borrow()
        .iter()
        .map(|notice| notice.id.clone())
        .collect();
    assert_eq!(announced, ["done/t1"]);
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.session().overlay().cloned()),
        Some(Overlay::Cards)
    );
    assert!(shell.read_with(cx, |shell, _| shell.landed_left("t1")));

    press(cx, "escape");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.session().overlay().cloned()),
        None
    );

    clicks.borrow_mut().push("done/t1".to_owned());
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.session().overlay().cloned()),
        Some(Overlay::Cards)
    );
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.current_card().map(|c| c.id)),
        Some("t1".to_owned())
    );
    click(cx, "Pin to canvas, ⏎");
    first.settle();
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.tick(window, cx));
    });
    press(cx, "escape");
    assert_seen(cx, &["Unpin"]);
    let notes = first.seed(|engine| desktop::pinned_notes(engine).expect("saved notes"));
    assert_eq!(notes[0].links, ["https://example.com/notes"]);
}

#[gpui::test]
fn waiting_task_detail_shows_inline_decision_and_resolves_approval(cx: &mut TestAppContext) {
    use orbist_desktop::session::Overlay;
    use orbist_engine::execution::Ask;
    use orbist_store::{Change, Record, Scope};

    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    type_into(cx, "Inspect orbist setup");
    press(cx, "enter");
    type_into(cx, "Delete old cache");
    press(cx, "enter");
    first.settle();

    first.seed(|engine| {
        for (task, command) in [
            ("t1", "ls -la ~/.local/share/orbist; orbist --help"),
            ("t2", "rm -rf /tmp/cache"),
        ] {
            let run = desktop::Run {
                task: task.into(),
                state: desktop::RunState::Working,
                detail: String::new(),
                account: "acct".into(),
                provider: "claude".into(),
                directory: Path::new("/work").into(),
                started: 1,
                ended: 0,
            };
            engine
                .commit_with(
                    None,
                    &[Change::Put(Record {
                        scope: Scope::Engine,
                        key: format!("desktop/run/{task}"),
                        value: serde_json::to_value(run).expect("run"),
                        updated_at: 0,
                    })],
                )
                .expect("seed run");
            let ask = Ask {
                tool: "Bash".into(),
                detail: command.into(),
            };
            let _ = desktop::request_approval(engine, task, &ask).expect("approval");
        }
    });
    first.settle();
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.tick(window, cx);
            shell.open_overlay(Overlay::TaskDetail("t1".into()), window, cx);
        });
    });
    cx.run_until_parked();
    assert_seen(cx, &["Show command", "Allow once, ⏎"]);
    click(cx, "Allow once, ⏎");
    first.settle();
    let remaining_after_allow = first.seed(|engine| {
        desktop::pending_approvals(engine)
            .expect("approvals")
            .into_iter()
            .map(|a| a.task)
            .collect::<Vec<_>>()
    });
    assert!(!remaining_after_allow.iter().any(|t| t == "t1"));

    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_overlay(Overlay::TaskDetail("t2".into()), window, cx);
        });
    });
    cx.run_until_parked();
    let deny_label = format!("Deny, {}", common::keycap("shift-m"));
    assert_seen(cx, &[&deny_label]);
    click(cx, &deny_label);
    first.settle();
    let remaining_after_deny = first.seed(|engine| {
        desktop::pending_approvals(engine)
            .expect("approvals")
            .into_iter()
            .map(|a| a.task)
            .collect::<Vec<_>>()
    });
    assert_eq!(remaining_after_deny, Vec::<String>::new());
}

#[gpui::test]
fn waiting_state_shows_canvas_badge_composer_count_and_cards_count(cx: &mut TestAppContext) {
    use orbist_desktop::session::Overlay;
    use orbist_engine::execution::Ask;
    use orbist_store::{Change, Record, Scope};

    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    type_into(cx, "Check local setup");
    press(cx, "enter");
    first.settle();

    first.seed(|engine| {
        let run = desktop::Run {
            task: "t1".into(),
            state: desktop::RunState::Working,
            detail: String::new(),
            account: "acct".into(),
            provider: "claude".into(),
            directory: Path::new("/work").into(),
            started: 1,
            ended: 0,
        };
        engine
            .commit_with(
                None,
                &[Change::Put(Record {
                    scope: Scope::Engine,
                    key: "desktop/run/t1".into(),
                    value: serde_json::to_value(run).expect("run"),
                    updated_at: 0,
                })],
            )
            .expect("seed run");
        let ask = Ask {
            tool: "Bash".into(),
            detail: "ls -la".into(),
        };
        let _ = desktop::request_approval(engine, "t1", &ask).expect("approval");
    });
    first.settle();
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.tick(window, cx));
    });
    cx.run_until_parked();
    assert_seen(cx, &["Needs you", "1 decision waiting", "1 cards"]);
    click(cx, "1 decision waiting");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.session().overlay().cloned()),
        Some(Overlay::Cards)
    );
}

#[gpui::test]
fn live_observe_shows_duration_calls_freeze_and_corpus(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let notes = project(folder.path(), &first, "notes");
    assert!(LiveWorkspace::new(Rc::clone(&first)).ask(&notes, "index the field notes"));
    first.settle();
    let task = work::tasks(
        &first.coordinator(),
        NavigationTarget::Project(ProjectId(1)),
    )
    .expect("readable tasks")
    .remove(0)
    .id
    .0;
    first.seed(move |engine| {
        spend(&mut desktop::Journal(engine), "work account", &task, 400).expect("a charge");
        desktop::record_turn(
            engine,
            &task,
            &desktop::Turn {
                message: "Read and index notes".into(),
                tokens: 400,
                duration_ms: 4_000,
                calls: vec![
                    desktop::Call {
                        tool: "read".into(),
                        arguments: "notes.md".into(),
                        failed: false,
                        duration_ms: 400,
                        tokens: 60,
                    },
                    desktop::Call {
                        tool: "edit".into(),
                        arguments: "index.md".into(),
                        failed: false,
                        duration_ms: 900,
                        tokens: 220,
                    },
                ],
            },
        )
        .expect("a turn");
    });

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Observe);
    assert_seen(
        cx,
        &[
            "Duration: 4s",
            "read notes.md",
            "60 tok · 400ms",
            "edit index.md",
            "220 tok · 900ms",
            "Start freeze recording",
            "Export corpus",
        ],
    );
    click(cx, "Start freeze recording");
    assert_seen(cx, &["Stop freeze recording"]);
    click(cx, "Stop freeze recording");
    assert_seen(cx, &["Start freeze recording"]);
    assert!(first.freeze_status().contains("stalls"));
    click(cx, "Export corpus");
    assert_seen(cx, &["Export corpus: Exported 1 events"]);
    assert!(folder.path().join("home").join("corpus.json").is_file());
}

#[gpui::test]
fn live_sharing_previews_declines_approves_and_sends_to_recording_sink(cx: &mut TestAppContext) {
    use orbist_engine::execution::{
        Scrubbed,
        disclosure::{Channel, Outbound},
    };
    use std::sync::{Arc, Mutex};

    struct RecordingSink(Arc<Mutex<Vec<(Channel, String, String)>>>);
    impl Outbound for RecordingSink {
        fn send(&mut self, channel: Channel, destination: &str, body: Scrubbed) {
            self.0.lock().expect("sink lock").push((
                channel,
                destination.to_owned(),
                body.value().to_string(),
            ));
        }
    }

    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = home(folder.path());
    let consent = folder.path().join("home/usage-consent");
    let recorded = Arc::new(Mutex::new(Vec::new()));
    first.set_diagnostic_sink(Box::new(RecordingSink(Arc::clone(&recorded))));
    first.register_diagnostic_secret(SecretString::from("sk-canary-live-secret-999"));
    first.seed(|engine| {
        spend(
            &mut desktop::Journal(engine),
            "acct-sk-canary-live-secret-999",
            "t1",
            420,
        )
        .expect("a charge");
    });

    assert!(!first.send_usage_report("acct", "orbist", 10, 1));
    assert_eq!(recorded.lock().expect("sink lock").len(), 0);

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Limits);
    cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(2400.0)));

    click(cx, "Usage reporting, off");
    assert_seen(
        cx,
        &[
            "Destination: This computer · diagnostics.jsonl",
            "Never included: your work, paths or keys",
            "Audit: off · no destination",
            "Feedback: off · requires preview",
            "Share",
            "Not now",
        ],
    );
    assert_eq!(recorded.lock().expect("sink lock").len(), 0);

    click(cx, "Not now");
    assert!(!consent.exists());
    assert_seen(cx, &["Usage reporting, off"]);
    assert_eq!(recorded.lock().expect("sink lock").len(), 0);

    click(cx, "Usage reporting, off");
    click(cx, "Share");
    assert_eq!(
        fs::read_to_string(&consent).expect("consent"),
        "This computer · diagnostics.jsonl"
    );
    assert_seen(cx, &["Usage reporting, on"]);
    {
        let sent = recorded.lock().expect("sink lock");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, Channel::Usage);
        assert_eq!(sent[0].1, "This computer · diagnostics.jsonl");
        assert!(!sent[0].2.contains("sk-canary-live-secret-999"));
        assert!(sent[0].2.contains("\"provider\":\"orbist\""));
        assert!(sent[0].2.contains("[masked]"));
    }

    click(cx, "Usage reporting, on");
    assert!(!consent.exists());
    assert_seen(cx, &["Usage reporting, off"]);
    assert!(!first.send_usage_report("acct", "orbist", 99, 2));
    assert_eq!(recorded.lock().expect("sink lock").len(), 1);
}

#[gpui::test]
fn removal_confirmations_keep_live_home_on_cancel(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(2400.)));
    common::show_settings(&shell, cx, SettingsTab::General);
    for (button, title, confirm) in [
        (
            "Reset this computer: Reset Orbist…",
            "Reset Orbist?",
            "Confirm reset",
        ),
        (
            "Remove the app: Uninstall Orbist…",
            "Uninstall Orbist?",
            "Confirm uninstall",
        ),
    ] {
        click(cx, button);
        assert_seen(
            cx,
            &[
                title,
                "Orbist will quit. Projects, checkouts and provider logins are kept.",
                confirm,
                "Cancel",
            ],
        );
        click(cx, "Cancel");
        assert!(!common::seen(cx, confirm));
        assert!(folder.path().join("home/desktop.redb").exists());
    }
}

#[gpui::test]
fn end_saved_desktop_grant_with_listener_off(cx: &mut TestAppContext) {
    use orbist_store::{Change, Record, Scope};
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    first.seed(|engine| {
        engine
            .commit_with(
                None,
                &[Change::Put(Record {
                    scope: Scope::Engine,
                    key: "remote/desktop/desk".into(),
                    value: serde_json::json!({"role": orbist_protocol::Role::Worker}),
                    updated_at: 0,
                })],
            )
            .expect("grant");
    });
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Devices);
    assert_seen(cx, &["desk: Worker"]);
    click(cx, "desk: End");
    first.settle();
    assert_eq!(first.devices().connections, Vec::<(String, String)>::new());
    drop(shell);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    drop(first);
    assert_eq!(
        home(folder.path()).devices().connections,
        Vec::<(String, String)>::new()
    );
}

#[test]
fn account_pool_controls_survive_refresh_and_clear() {
    use orbist_protocol::local::AccountSetting as Field;
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    signed_in(&first, &[Harness::Claude, Harness::Codex]);
    let id = first.intelligence().accounts[0].id();
    let identity = desktop::accounts(&first.coordinator()).expect("accounts")[0]
        .sign_in
        .identity
        .clone();
    for enabled in [true, false] {
        for (setting, value) in [
            (Field::Reserve, "on"),
            (Field::Cap, "1"),
            (Field::Cooldown, "on"),
        ] {
            first
                .configure_account(&id, setting, if enabled { value } else { "off" }.into())
                .expect("configure");
            first.settle();
        }
        let pool = orbist_engine::execution::pool_account(
            &desktop::Journal(&mut first.coordinator()),
            &identity,
        )
        .expect("pool");
        assert_eq!(pool.metrics["reserve"] == "interactive", enabled);
        assert_eq!(pool.metrics.contains_key("cooldown"), enabled);
        assert_eq!(
            pool.metrics.get("cap").map(String::as_str),
            enabled.then_some("1")
        );
    }
}

#[test]
fn register_firstmate_folder_with_local_defaults() {
    use orbist_desktop::sources::ProjectChange;
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    let source = folder.path().join("legacy");
    fs::create_dir(&source).expect("existing folder");
    fs::write(source.join("notes"), "original").expect("legacy file");
    assert!(first.set_projects_home("relative").is_err());
    first
        .set_projects_home(&folder.path().to_string_lossy())
        .expect("root");
    first.set_task_key("OLD");
    first
        .add_project("legacy", "Continue")
        .expect("project added");
    first.settle();
    first.change_project(0, &ProjectChange::Rigor(2));
    first.settle();
    first.change_project(0, &ProjectChange::CostLimit(1));
    first.settle();
    drop(first);
    let reopened = home(folder.path());
    assert_eq!(reopened.task_key(), "OLD");
    assert_eq!(reopened.projects()[0].rigor, 2);
    assert_eq!(reopened.projects()[0].cost_limit, 1);
    assert_eq!(
        fs::read_to_string(source.join("notes")).expect("notes"),
        "original"
    );
}

#[gpui::test]
fn wrapped_uses_live_period_without_an_ask(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Usage);
    click(cx, "Wrapped");
    assert_seen(cx, &["No usage in this period"]);
    assert_eq!(asks(&first, NavigationTarget::Global), Vec::<String>::new());
}

#[test]
fn board_uses_recorded_completion_times() {
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    for (ended, recent) in [(now, true), (now - 7 * 86_400, false), (0, false)] {
        first.seed(move |engine| seed_run(engine, desktop::RunState::Done, ended));
        assert_eq!(
            LiveWorkspace::new(Rc::clone(&first)).recent_completion("t1"),
            recent
        );
    }
}

#[gpui::test]
fn move_secret_uses_the_masked_vault_form(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("temporary home");
    let first = home(folder.path());
    signed_in(&first, &[Harness::Claude]);
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    common::show_settings(&shell, cx, SettingsTab::Secrets);
    click(cx, "Move");
    assert_seen(
        cx,
        &["Copy one secret into the keyring. The source stays unchanged."],
    );
    click(cx, "Secret name");
    type_into(cx, "DEPLOY_KEY");
    click(cx, "Secret value");
    type_into(cx, "private-fixture");
    click(cx, "Save secret");
    first.settle();
    assert_eq!(first.secrets().secrets[0].name, "DEPLOY_KEY");
    assert_eq!(asks(&first, NavigationTarget::Global), Vec::<String>::new());
}

#[gpui::test]
fn live_toolbar_popovers_return_focus(cx: &mut TestAppContext) {
    orbist_trace::skip!("Live keyboard and accessible label journey");
    let folder = tempfile::tempdir().expect("temporary folder");
    let first = home(folder.path());
    let notes = project(folder.path(), &first, "notes");
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    cx.simulate_accessibility_activation();
    assert_seen(
        cx,
        &[
            "First mate switcher",
            "Motion controls",
            "Keyboard shortcuts",
        ],
    );
    press(cx, "f6");
    for label in [
        "Manage first mates",
        "Always reduce motion",
        "All keyboard shortcuts",
    ] {
        let invoker = cx
            .update(|window, cx| window.focused(cx))
            .expect("focused button");
        press(cx, "enter");
        assert_seen(cx, &[label]);
        let tree = cx
            .update(|window, _| window.debug_a11y_tree_json())
            .expect("screen reader tree");
        let tree: serde_json::Value = serde_json::from_str(&tree).expect("accessibility data");
        assert!(
            tree["nodes"]
                .as_object()
                .expect("accessible nodes")
                .values()
                .any(|node| { node["aria"]["role"] == "Button" && node["aria"]["label"] == label })
        );
        assert!(!cx.update(|window, _| invoker.is_focused(window)));
        press(cx, "escape");
        assert!(!common::seen(cx, label));
        assert!(cx.update(|window, _| invoker.is_focused(window)));
        press(cx, "tab");
    }
    press(cx, "enter down enter");
    assert_eq!(active(&shell, cx), notes);
    press(cx, "f6 tab enter enter");
    assert!(cx.update(|_, cx| cx.reduce_motion()));
    assert!(first.appearance().reduced_motion);
}

#[gpui::test]
fn live_toolbar_tray_tracks_the_service_pause_switch(cx: &mut TestAppContext) {
    use orbist_desktop::tray::TrayAction;

    orbist_trace::skip!("Exercise tray commands against an isolated service");
    let folder = tempfile::tempdir().expect("temporary home");
    let home = home(folder.path());
    let (shell, cx) = window(cx, &home);
    for (label, paused) in [("Pause all", true), ("Resume all", false)] {
        let action = TrayAction::automation(home.all_paused());
        assert_eq!(action.label(), label);
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.tray(action, window, cx));
        });
        home.settle();
        assert_eq!(home.all_paused(), paused);
    }
}

#[gpui::test]
fn general_shows_live_choices_and_restores_them_after_restart(cx: &mut TestAppContext) {
    orbist_trace::skip!("Reduced-motion window journey in a temporary home");
    let folder = tempfile::tempdir().expect("temporary home");
    let state = folder.path().join("home");
    fs::create_dir(&state).expect("home");
    fs::write(state.join("managed-policy.json"), r#"{"agent/Bash":"Ask"}"#).expect("policy");
    {
        let first = home(folder.path());
        let (shell, cx) = window(cx, &first);
        press(cx, "enter");
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(3200.)));
        cx.update(|_, cx| cx.set_reduce_motion(true));
        common::show_settings(&shell, cx, SettingsTab::General);
        assert_seen(
            cx,
            &[
                "Everyday",
                "Start at login, off",
                "Notify me when my first mate needs me, on",
                if cfg!(target_os = "macos") {
                    "Show in dock: Orbist cannot hide its dock icon yet"
                } else {
                    "Show in dock: Mac only"
                },
                "Working files",
                "Keep a closed task's working files, on",
                "How long to keep working files, Forever",
                "Claude Code policy",
                "Orbist approves",
                "managed-policy.json · 1",
                "Dictation",
                "Verify",
                "Updates",
                "Release channel: Stable",
                "Check for updates",
                "Start over",
                "Purge task data: Purge",
                "Delete all local data: Delete",
                "Reset this computer: Reset Orbist…",
                "Remove the app: Uninstall Orbist…",
            ],
        );
        press(cx, "tab");
        press(cx, "tab");
        press(cx, "tab");
        press(cx, "enter");
        assert_seen(cx, &["Notify me when my first mate needs me, off"]);
        assert!(!shell.read_with(cx, |shell, _| shell.notify_enabled()));
        assert!(cx.update(|_, cx| cx.reduce_motion()));
        click(cx, "How long to keep working files: 7 days");
        assert_seen(cx, &["How long to keep working files, 7 days"]);
        drop(shell);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    cx.run_until_parked();
    let reopened = home(folder.path());
    let (shell, cx) = window(cx, &reopened);
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(3200.)));
    common::show_settings(&shell, cx, SettingsTab::General);
    assert_seen(
        cx,
        &[
            "Notify me when my first mate needs me, off",
            "How long to keep working files, 7 days",
        ],
    );
    assert!(!shell.read_with(cx, |shell, _| shell.notify_enabled()));
}

#[gpui::test]
fn check_drift_button_discovers_preserves_and_clears_findings(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("tempdir");
    let first = home(folder.path());
    let repo = folder.path().join("alpha");
    fs::create_dir_all(repo.join("docs")).expect("docs dir");
    fs::create_dir_all(repo.join("src")).expect("src dir");
    fs::write(repo.join("docs/product.md"), "timeout = 30s\n").expect("spec");
    fs::write(repo.join("src/app.rs"), "const timeout = 60s;\n").expect("code");
    project(folder.path(), &first, "alpha");

    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(3200.)));
    common::show_settings(&shell, cx, SettingsTab::ProjectPage(0));

    let drift_cards = |home: &Rc<Home>| -> Vec<_> {
        LiveWorkspace::new(Rc::clone(home))
            .deck("project/1")
            .into_iter()
            .filter(|card| card.id.starts_with("drift/"))
            .collect()
    };

    click(cx, "Specification: Check drift");
    first.settle();
    let drifted = drift_cards(&first);
    assert_eq!(drifted.len(), 1);
    assert!(
        drifted[0].lead.contains("docs/product.md:1=30s"),
        "{}",
        drifted[0].lead
    );
    assert!(
        drifted[0].lead.contains("src/app.rs:1=60s"),
        "{}",
        drifted[0].lead
    );

    fs::remove_file(repo.join("src/app.rs")).expect("remove code");
    click(cx, "Specification: Check drift");
    first.settle();
    let reason = "Could not check for drift: no documentation, code or test files found to compare";
    assert_seen(cx, &[reason]);
    assert_eq!(drift_cards(&first).len(), 1);

    fs::write(repo.join("src/app.rs"), "const timeout = 30s;\n").expect("restore agreeing code");
    click(cx, "Specification: Check drift");
    first.settle();
    assert!(!common::seen(cx, reason));
    assert!(drift_cards(&first).is_empty());
}
