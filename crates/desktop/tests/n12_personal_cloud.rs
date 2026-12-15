mod common;

use common::{assert_seen, click, open_settings, seen, show_settings};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn inspect_health(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    for (name, revision) in [
        ("octo-desktop", 12),
        ("studio-mac", 12),
        ("home-server", 11),
        ("laptop", 10),
    ] {
        click(cx, &format!("{name}: Health and history"));
        assert_seen(
            cx,
            &[
                &format!("Configuration · rev {revision}"),
                "Last contact · 14:31",
                "Memory · 8 / 16 GB",
                "Agents · 1 / 3",
                "Builds · 0 / 1",
                "Open session",
            ],
        );
        if name == "laptop" {
            assert_seen(
                cx,
                &[
                    "Readings stale",
                    "Power · Battery",
                    "Connection · Offline",
                    "Recommendation · Reconnect before dispatch",
                ],
            );
        }
        click(cx, "Open session");
        assert_seen(cx, &[&format!("Machine setup · {name}")]);
        if name == "studio-mac" {
            click(cx, "Show sign-in steps");
            assert_seen(
                cx,
                &["Sign in to Codex on studio-mac. Credentials stay there."],
            );
            assert!(!seen(cx, "Setup complete"));
        }
        show_settings(&shell, cx, SettingsTab::Devices);
    }
    assert!(!seen(cx, "iPhone: Health and history"));
}

#[gpui::test]
fn power_settings_are_scoped_to_the_selected_host(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::DeviceHealth(1));
    assert_seen(cx, &["Smart wake, off", "Smart sleep, off"]);
    click(cx, "Smart wake, off");
    assert_seen(cx, &["Smart wake, on", "Smart sleep, off"]);
    click(cx, "Smart sleep, off");
    show_settings(&shell, cx, SettingsTab::DeviceHealth(0));
    assert_seen(cx, &["Smart wake, off", "Smart sleep, off"]);
    show_settings(&shell, cx, SettingsTab::DeviceHealth(1));
    assert_seen(cx, &["Smart wake, on", "Smart sleep, on"]);
}
