mod common;

use common::{assert_seen, click, open, seen, show_settings};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn skip_once(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::first_run());
    assert_seen(
        cx,
        &[
            "Continue with GitHub",
            "Continue with Google",
            "Skip and work locally",
        ],
    );
    cx.simulate_keystrokes("escape");
    assert!(!shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    show_settings(&shell, cx, SettingsTab::PersonalCloud);
    assert!(!seen(cx, "Continue with GitHub"));
    click(cx, "Primary: Orbist Managed");
    assert_seen(cx, &["Continue with GitHub", "Continue with Google"]);
    click(cx, "Cancel");
    assert_seen(cx, &["Primary · Local"]);
    assert!(!seen(cx, "Continue with Google"));
}

#[gpui::test]
fn sign_in_does_not_pair_or_enable_sync(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::first_run());
    let devices = shell.read_with(cx, |shell, _| shell.sources().devices().devices);
    common::press(cx, &common::primary_key("2"));
    assert!(!shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.sources().devices().devices),
        devices
    );
    show_settings(&shell, cx, SettingsTab::PersonalCloud);
    assert_seen(
        cx,
        &["Orbist account · Google", "Primary · Local", "Sign out"],
    );
    show_settings(&shell, cx, SettingsTab::Devices);
    assert_seen(cx, &["Orbist account · Google", "Sign out"]);
    click(cx, "Sign out");
    assert!(!seen(cx, "Orbist account · Google"));
    show_settings(&shell, cx, SettingsTab::PersonalCloud);
    assert_seen(cx, &["Sign in", "Primary · Local"]);
}
