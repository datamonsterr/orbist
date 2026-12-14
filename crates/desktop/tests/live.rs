#![allow(clippy::expect_used)]

mod common;

use std::fs;
use std::path::Path;
use std::rc::Rc;

use common::{assert_seen, click, open_with, press, type_into};
use gpui::{Entity, TestAppContext, VisualTestContext};
use orbist_desktop::live::{Home, LiveWorkspace};
use orbist_desktop::model::Workspace;
use orbist_desktop::pages::SettingsTab;
use orbist_desktop::sources::ProjectSource;
use orbist_desktop::ui::Shell;
use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::work;

fn home(folder: &Path) -> Rc<Home> {
    Home::open(&folder.join("home")).expect("a home in a temporary folder")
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
    home.add_project(&path.to_string_lossy(), &format!("Build {name}"));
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
    assert!(!LiveWorkspace::new(first).needs_first_run());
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
        assert_eq!(shell.read_with(cx, Shell::composer_text), "");
        assert_eq!(
            asks(&first, NavigationTarget::Project(ProjectId(1))),
            ["index the field notes"]
        );
        assert_eq!(asks(&first, NavigationTarget::Global), Vec::<String>::new());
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
    let notes = project(folder.path(), &first, "notes");
    let workspace = LiveWorkspace::new(Rc::clone(&first));
    assert!(workspace.ask(&notes, "pair the phone"));
    work::block(&mut first.coordinator(), "t1", "Which phone?").expect("a question");
    let (shell, cx) = window(cx, &first);
    press(cx, "enter");
    assert_eq!(active(&shell, cx), "global");
    click(cx, "t1: Which phone?");
    assert_eq!(active(&shell, cx), notes);
    assert_seen(cx, &["Which phone?"]);
    click(cx, "Your own answer");
    type_into(cx, "the old one");
    press(cx, "enter");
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
