mod common;

use common::{assert_seen, assert_spoken, click, open_rows, open_settings, show_settings};
use gpui::TestAppContext;
use orbist_desktop::card::fact;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn explain_waiting_route(cx: &mut TestAppContext) {
    let rows = vec![
        fact("Route", "claude-opus on the work account"),
        fact("Skipped", "personal account: policy forbids this project"),
        fact("Allowance", "about 40% left, estimated"),
        fact("Waiting", "because the work account resets in 2h 10m"),
        fact("Cost of this task", "$1.84, 88k tokens"),
        fact("Today", "$6.20 across 4 tasks"),
    ];
    let (_, cx) = open_rows(cx, "Why this task waits", rows.clone());
    assert_spoken(cx, &rows);
}

#[gpui::test]
fn models_and_usage_explain_routes_and_cost(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Routing);
    assert_seen(
        cx,
        &[
            "Chosen: claude-sonnet-5-5 on the work account",
            "Skipped: personal account: policy forbids this project",
            "Waiting: the work account resets in 2h 10m",
            "Allowance: about 40% left, estimated",
        ],
    );
    show_settings(&shell, cx, SettingsTab::Models);
    assert_seen(cx, &["low: gpt-5.5-mini first, then claude-haiku-5-5"]);
    show_settings(&shell, cx, SettingsTab::Routing);
    click(cx, "Routing mode: Preview");
    let mode = shell.read_with(cx, |shell, _| shell.sources().models().routing_mode);
    assert_eq!(mode, 1);
    show_settings(&shell, cx, SettingsTab::Usage);
    click(cx, "Show usage as: Estimated $");
    assert_seen(
        cx,
        &[
            "Spent: $42.10 in 30 days",
            "Fit routing on one row: $1.84, estimated",
        ],
    );
    click(cx, "Period: 7 days");
    assert_seen(cx, &["Spent: $42.10 in 7 days"]);
}
