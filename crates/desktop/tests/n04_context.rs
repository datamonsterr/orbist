mod common;

use common::{
    assert_seen, assert_spoken, click, open_rows, open_settings, seen, show_settings, type_into,
};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::flows::{Feedback, Project};
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn create_folder_projects(cx: &mut TestAppContext) {
    let bare = Project::new("~/work/fieldnotes", "Make notes searchable", &[]);
    assert!(
        bare.rows()
            .iter()
            .all(|row| !row.label.starts_with("Git") && row.label != "Delivery target")
    );
    let multi = Project::new("~/work/apps", "Two apps, one goal", &["ios", "web"]);
    assert_eq!(multi.goal, "Two apps, one goal");
    assert_eq!(multi.folder, "~/work/apps");
    let (_, cx) = open_rows(cx, "New project", multi.rows());
    assert_spoken(cx, &multi.rows());
    assert!(!seen(cx, "Git repository: fieldnotes"));
}

#[gpui::test]
fn add_a_folder_project_from_settings(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Projects);
    click(cx, "Add: Folder on this computer");
    click(cx, "Folder to add");
    type_into(cx, "~/work/garden");
    click(cx, "Goal of the project");
    type_into(cx, "Plan the beds");
    click(cx, "New project: Add project");
    assert_seen(cx, &["garden: no repository"]);
    show_settings(&shell, cx, SettingsTab::ProjectPage(3));
    assert_seen(cx, &["Goal: Plan the beds"]);
    assert!(!seen(cx, "Delivery: Local merge"));
}

#[gpui::test]
fn repeated_correction_is_proposed_on_runbooks(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Runbooks);
    assert_seen(
        cx,
        &[
            "Proposed rule: use sentence case",
            "Evidence: you corrected this 2 times",
            "Scope: this project",
            "Undo: remove it in Project knowledge",
        ],
    );
    click(cx, "Approval: Dismiss");
    assert!(!seen(cx, "Proposed rule: use sentence case"));
}

#[gpui::test]
fn automation_rule_needs_its_exact_text(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Automation);
    assert_seen(cx, &["Morning review: orbist, in 3h · 08:30, Draft"]);
    click(cx, "Morning review: Open");
    let declared = shell.read_with(cx, |shell, _| shell.sources().rules()[0].declared());
    assert_seen(cx, &[&format!("Exact text: {declared}"), "State: Draft"]);
    click(cx, "Turn on");
    assert_seen(cx, &["State: On"]);
    shell.update(cx, |shell, cx| {
        shell.sources().edit_rule(0, "delete old branches.");
        cx.notify();
    });
    assert_seen(cx, &["State: Changed, approve again"]);
    show_settings(&shell, cx, SettingsTab::Automation);
    click(cx, "Pause all, off");
    assert_seen(cx, &["Dependency sweep: orbist, Mon 09:00, Paused"]);
}

#[gpui::test]
fn suggest_repeat_feedback(cx: &mut TestAppContext) {
    let mut feedback = Feedback::default();
    feedback.correct("use sentence case");
    assert_eq!(feedback.proposal(), None);
    feedback.correct("use sentence case");
    let proposal = feedback.proposal().unwrap_or_default();
    let labels: Vec<_> = proposal.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(
        labels,
        ["Proposed rule", "Evidence", "Scope", "Approval", "Undo"]
    );
    feedback.dismissed = true;
    assert_eq!(feedback.proposal(), None);
    let (_, cx) = open_rows(cx, "Remember this?", proposal.clone());
    assert_spoken(cx, &proposal);
}
