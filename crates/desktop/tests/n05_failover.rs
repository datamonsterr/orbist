mod common;

use common::{assert_seen, assert_spoken, open_rows, open_settings};
use gpui::TestAppContext;
use orbist_desktop::card::fact;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn explain_standby_readiness(cx: &mut TestAppContext) {
    let rows = vec![
        fact("Active", "this computer"),
        fact("Last checkpoint", "14:02, event 812"),
        fact("Standby gap", "Studio is 3 events behind"),
        fact("Witness", "build host, voting only"),
        fact("Election", "blocked: only one vote is reachable"),
        fact("Remedy", "wake Studio or the build host"),
    ];
    let (_, cx) = open_rows(cx, "Devices", rows.clone());
    assert_spoken(cx, &rows);
}

#[gpui::test]
fn devices_explain_a_blocked_election(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    assert_seen(
        cx,
        &[
            "Active: this computer",
            "Last checkpoint: 14:02, event 812",
            "Standby gap: home-server is 3 events behind",
            "Witness: laptop, voting only",
            "Election: blocked: only one vote is reachable",
            "Remedy: Wake home-server, or keep this computer on",
        ],
    );
}
