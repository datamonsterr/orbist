mod common;

use common::{assert_seen, assert_spoken, open_cards, open_rows, open_settings};
use gpui::TestAppContext;
use orbist_desktop::card::{Card, Chip, Hotkey, fact, primary, secondary};
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::flows::{Configuration, SETTING_NAMES, group_accounts};
use orbist_desktop::pages::SettingsTab;
use orbist_desktop::sources::DeviceSource;

#[gpui::test]
fn inspect_setting_sources(cx: &mut TestAppContext) {
    let mut configuration = Configuration::machine_default("build host");
    configuration.override_in_project("Harness", "codex");
    configuration.override_in_project("Credential", "TOKEN=abc123");
    let rows = configuration.rows();
    assert_eq!(rows.len(), SETTING_NAMES.len());
    assert_eq!(
        rows.first().map(|row| row.value.as_str()),
        Some("codex, project override, on build host, revision 2")
    );
    let (_, cx) = open_rows(cx, "Configuration", rows.clone());
    assert_spoken(cx, &rows);
    assert!(rows.iter().all(|row| !row.spoken().contains("abc123")));
}

#[gpui::test]
fn group_signed_accounts(cx: &mut TestAppContext) {
    let rows = group_accounts(&[
        ("work account", "this computer"),
        ("work account", "build host"),
        ("personal", "this computer"),
    ]);
    assert_eq!(rows.len(), 2);
    let (_, cx) = open_rows(cx, "Accounts", rows);
    assert_seen(
        cx,
        &[
            "work account: this computer, build host",
            "personal: this computer",
        ],
    );
}

#[gpui::test]
fn explain_boundary_change(cx: &mut TestAppContext) {
    let rows = vec![
        fact("Target", "Studio"),
        fact("Operation", "install a system service"),
        fact("Data", "task history and settings"),
        fact("Scope", "every project on Studio"),
        fact("Consequence", "it starts before you sign in"),
    ];
    let card = Card::new(
        "boundary",
        Chip::RequiredAction,
        "Install on Studio?",
        "Devices",
    )
    .rows("Before you grant it", rows.clone())
    .action(primary("Grant"))
    .action(secondary("Not now", Hotkey::Escape));
    let (_, cx) = open_cards(cx, vec![card]);
    assert_spoken(cx, &rows);
}

#[gpui::test]
fn devices_show_where_each_setting_comes_from(cx: &mut TestAppContext) {
    let workspace = FixtureWorkspace::sample();
    let rows = workspace.settings_data.devices().configuration.rows();
    let (_, cx) = open_settings(cx, workspace, SettingsTab::Devices);
    assert_spoken(cx, &rows);
}

#[gpui::test]
fn intelligence_lists_each_account_once(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Intelligence);
    assert_seen(
        cx,
        &[
            "Claude · Personal: this computer, home-server",
            "Codex · Work: this computer",
        ],
    );
}
