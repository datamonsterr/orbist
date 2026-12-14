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
