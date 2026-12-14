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
