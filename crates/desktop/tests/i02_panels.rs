mod common;

use common::{click, open_settings, seen};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;
use orbist_desktop::session::Panel;

#[gpui::test]
fn panel_settings_drive_the_rails(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Panels);
    click(cx, "Activity: Collapsed");
    click(cx, "Activity: Hidden");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.session().panel()),
        Some(Panel::Activity)
    );
    click(cx, "Activity: Shown");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.session().panel()),
        None
    );
    click(cx, "Knowledge: Collapsed");
    click(cx, "Crew: Shown");
    click(cx, "Crew: Collapsed");
    click(cx, "Back to the workspace");
    assert!(seen(cx, "Activity"));
    assert!(!seen(cx, "Knowledge"));
    assert!(!seen(cx, "Working: 1") && !seen(cx, "Asking you: 1"));
}

#[gpui::test]
fn panels_can_be_moved_and_removed(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Panels);
    assert!(seen(cx, "Activity: left rail, Collapsed"));
    click(cx, "Activity: Move");
    click(cx, "Activity: Move");
    assert!(seen(cx, "Activity: right rail, Collapsed"));
    click(cx, "Knowledge: Remove");
    assert!(!seen(cx, "Knowledge: left rail, Collapsed"));
    click(cx, "Reset to defaults: Reset");
    assert!(seen(cx, "Knowledge: left rail, Collapsed"));
    assert!(seen(cx, "Activity: left rail, Collapsed"));
}

#[gpui::test]
fn batches_can_open_and_hide(cx: &mut TestAppContext) {
    orbist_trace::skip!("Verify the optional delivery panel from both rails and settings");
    let (shell, cx) = common::open(cx, FixtureWorkspace::sample());
    click(cx, "Batches");
    assert!(seen(cx, "Batches panel"));
    assert_eq!(
        shell.read_with(cx, |s, _| s.session().panel()),
        Some(Panel::Batches)
    );
    common::show_settings(&shell, cx, SettingsTab::Panels);
    click(cx, "Batches: Collapsed");
    click(cx, "Back to the workspace");
    assert!(!seen(cx, "Batches"));
    assert!(!seen(cx, "Batches panel"));
}
