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

#[gpui::test]
fn unavailable_apps_leave_skip_enabled(cx: &mut TestAppContext) {
    let workspace = FixtureWorkspace::first_run();
    workspace.set_cloud_setup(vec![], vec![]);
    let (shell, cx) = open(cx, workspace);
    let disabled = [
        "Continue with GitHub · Disabled",
        "Continue with Google · Disabled",
        "This build has no GitHub or Google sign-in app.",
        "Setup steps",
    ];
    assert_seen(cx, &disabled);
    click(cx, disabled[0]);
    click(cx, disabled[1]);
    for shortcut in ["1", "2"] {
        common::press(cx, &common::primary_key(shortcut));
        assert!(shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    }
    click(cx, "Skip and work locally");
    assert!(!shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    show_settings(&shell, cx, SettingsTab::PersonalCloud);
    click(cx, "Sign in");
    assert_seen(cx, &disabled);
    click(cx, disabled[0]);
    assert!(!seen(cx, "Sign out"));
}

#[gpui::test]
fn only_advertised_sign_in_works(cx: &mut TestAppContext) {
    let workspace = FixtureWorkspace::first_run();
    workspace.set_cloud_setup(vec![orbist_cloud::Issuer::Google], vec![]);
    let (shell, cx) = open(cx, workspace);
    assert_seen(
        cx,
        &[
            "This build has no GitHub sign-in app.",
            "Continue with Google",
        ],
    );
    common::press(cx, &common::primary_key("1"));
    assert!(shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    common::press(cx, &common::primary_key("2"));
    assert!(!shell.read_with(cx, |shell, _| shell.session().in_first_run()));
}
