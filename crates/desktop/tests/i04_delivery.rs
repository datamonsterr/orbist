mod common;

use common::{assert_seen, assert_spoken, click, open_rows, open_settings, seen, show_settings};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::flows::Project;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn setup_project_types(cx: &mut TestAppContext) {
    let mut none = Project::new("~/work/fieldnotes", "Make notes searchable", &[]);
    none.rename("Field research");
    none.tag("research");
    none.tag("research");
    assert_eq!(none.tags, ["research"]);
    assert_eq!(none.name, "Field research");
    assert!(none.rows().iter().all(|row| row.label != "Delivery target"));
    let one = Project::new("~/work/orbist", "Ship the desktop", &["orbist"]);
    assert_eq!(
        one.rows()
            .iter()
            .filter(|row| row.label == "Delivery target")
            .count(),
        1
    );
    let multi = Project::new("~/work/apps", "Two apps, one goal", &["ios", "web"]);
    assert_eq!(
        multi
            .rows()
            .iter()
            .filter(|row| row.label == "Delivery target")
            .count(),
        2
    );
    let (_, cx) = open_rows(cx, "Project", multi.rows());
    assert_spoken(cx, &multi.rows());
    assert!(!seen(cx, "Delivery target: Field research"));
}

#[gpui::test]
fn project_pages_show_delivery_only_for_repositories(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Projects);
    assert_seen(
        cx,
        &[
            "fieldnotes: no repository",
            "orbist: 1 repository",
            "apps: 2 repositories",
        ],
    );
    click(cx, "fieldnotes: Open");
    assert_seen(
        cx,
        &[
            "Goal: Make field research searchable",
            "Folder: ~/work/fieldnotes",
        ],
    );
    assert!(!seen(cx, "Delivery: Local merge"));
    show_settings(&shell, cx, SettingsTab::ProjectPage(2));
    assert_seen(
        cx,
        &[
            "Delivery target: ios",
            "Delivery target: web",
            "Instructions: AGENTS.md",
        ],
    );
    click(cx, "Delivery: Local merge");
    let delivery = shell.read_with(cx, |shell, _| shell.sources().projects()[2].delivery);
    assert_eq!(delivery, 1);
}
