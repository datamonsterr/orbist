mod common;

use common::{assert_seen, click, open, open_settings, press, seen};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::keys::Command;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn sign_in_is_a_standalone_first_run_step(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::first_run());
    assert_seen(
        cx,
        &[
            "Orbist",
            "orbist",
            "Keep your work within reach",
            "Continue with GitHub",
            "Continue with Google",
            "Skip and work locally",
        ],
    );
    assert!(seen(
        cx,
        "Find locked workspaces, set up encrypted sync and recover on another computer. Sign-in alone grants no device access. Agent logins stay separate."
    ));
    for chrome in [
        Command::Search.accessible_label(),
        Command::Cards.accessible_label(),
        Command::Settings.accessible_label(),
    ] {
        assert!(!seen(cx, &chrome), "workspace chrome {chrome:?} is shown");
    }
    assert!(shell.read_with(cx, |shell, _| shell.session().in_first_run()));
}

#[gpui::test]
fn skip_row_leaves_first_run_without_signing_in(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::first_run());
    click(cx, "Skip and work locally");
    assert!(!shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    assert!(seen(cx, &Command::Search.accessible_label()));
}

#[gpui::test]
fn device_health_links_back_to_setup_and_work(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::DeviceHealth(1));
    assert_seen(
        cx,
        &[
            "Back: Settings / Devices",
            "Available · No adjustment recommended · external power · 1 / 3 agents · 0 / 1 builds",
            "Memory · 8 GB free · 8 / 16 GB used",
            "Configuration applied · Matches the workspace template. · rev 12",
            "14:29 · Build finished · Moonrise / Star chart",
            "Open work: Moonrise / Star chart",
            "Machine setup",
            "Open session",
        ],
    );
    click(cx, "Open work: Moonrise / Star chart");
    assert_seen(cx, &["Save project defaults"]);
    assert!(!seen(cx, "Open session"));
}

#[gpui::test]
fn device_health_flags_a_configuration_behind_the_workspace(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::DeviceHealth(2));
    assert_seen(
        cx,
        &["Configuration applied · Behind the workspace template. · rev 11"],
    );
}

#[gpui::test]
fn breadcrumb_returns_to_devices(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::DeviceHealth(1));
    click(cx, "Back: Settings / Devices");
    assert_seen(cx, &["studio-mac: Health and history"]);
    assert!(!seen(cx, "Back: Settings / Devices"));
}

#[gpui::test]
fn machine_setup_frames_pair_and_hold_the_session_card(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::MachineSetup(1));
    assert_seen(
        cx,
        &[
            "Back: Settings / Devices",
            "studio-mac · misty comet",
            "Template · Studio defaults",
            "Role · Worker",
            "Pair and set up",
            "Machine setup · studio-mac",
            "Attention",
            "View record",
            "Show sign-in steps",
            "Sign in",
            "✓ Pair",
        ],
    );
    click(cx, "Pair and set up");
    assert_seen(cx, &["Waiting for confirmation"]);
}

#[gpui::test]
fn machine_setup_record_and_sign_in_steps(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::MachineSetup(1));
    click(cx, "Show sign-in steps");
    assert_seen(
        cx,
        &["Sign in to Codex on studio-mac. Credentials stay there."],
    );
    assert!(!seen(cx, "Attention") || seen(cx, "Resume setup"));
    click(cx, "View record");
    assert_seen(
        cx,
        &["Configuration applied · Matches the workspace template. · rev 12"],
    );
}

#[gpui::test]
fn escape_leaves_machine_setup_for_devices(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::MachineSetup(1));
    press(cx, "escape");
    assert_seen(cx, &["studio-mac: Health and history"]);
}

#[gpui::test]
fn finished_setup_shows_only_the_record(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::MachineSetup(0));
    assert_seen(
        cx,
        &[
            "Machine setup · octo-desktop",
            "Setup complete",
            "View record",
        ],
    );
    assert!(!seen(cx, "Pair and set up"));
    assert!(!seen(cx, "Attention"));
}
