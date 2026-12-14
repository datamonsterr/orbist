mod common;

use common::{assert_seen, assert_spoken, click, open_rows, open_settings};
use gpui::TestAppContext;
use orbist_desktop::card::fact;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::flows::{Constraint, Placement, Workload};
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn present_machine_presets(cx: &mut TestAppContext) {
    let mut placement = Placement {
        recommended: Workload::Balanced,
        chosen: None,
    };
    assert_eq!(placement.order().first(), Some(&Workload::Balanced));
    placement.choose(Workload::Background);
    placement.recommend(Workload::Dedicated);
    assert_eq!(
        placement.active(),
        Workload::Background,
        "the override stays"
    );
    let mut rows: Vec<_> = placement
        .order()
        .into_iter()
        .map(|workload| fact("Workload", workload.name()))
        .collect();
    rows.push(fact("Access profile", "Worker, set separately"));
    rows.push(fact("Advanced", "CPU, memory and crew slots"));
    let (_, cx) = open_rows(cx, "Studio", rows.clone());
    assert_spoken(cx, &rows);
}

#[gpui::test]
fn explain_blocked_placement(cx: &mut TestAppContext) {
    let rows: Vec<_> = Constraint::ALL
        .into_iter()
        .map(|constraint| {
            let (route, reason) = constraint.refusal();
            fact(route, reason)
        })
        .collect();
    let mut reasons: Vec<_> = rows.iter().map(|row| row.value.clone()).collect();
    reasons.dedup();
    assert_eq!(reasons.len(), 6);
    let (_, cx) = open_rows(cx, "Why it cannot run", rows.clone());
    assert_spoken(cx, &rows);
}

#[gpui::test]
fn warn_before_shortage(cx: &mut TestAppContext) {
    let rows = vec![
        fact("Affected", "FM3K-118 and FM3K-120"),
        fact("Shortfall", "Claude allowance, about 30 minutes early"),
        fact("Resets", "time unknown"),
        fact("Remedy", "move to Codex or wait"),
    ];
    let (_, cx) = open_rows(cx, "Running low", rows.clone());
    assert_spoken(cx, &rows);
}

#[gpui::test]
fn devices_offer_the_recommended_preset_first(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    assert_seen(
        cx,
        &[
            "Workload: Balanced",
            "Workload: Dedicated",
            "Workload: Background",
            "Workload: Paused",
            "Access profile: Worker, set separately",
            "Advanced: CPU, memory and crew slots",
        ],
    );
    click(cx, "Workload: Background");
    let chosen = shell.read_with(cx, |shell, _| shell.sources().devices().placement.chosen);
    assert_eq!(chosen, Some(Workload::Background));
}

#[gpui::test]
fn devices_name_each_constraint(cx: &mut TestAppContext) {
    let workspace = FixtureWorkspace::sample();
    workspace.settings_data.set_refusals(&Constraint::ALL);
    let (_, cx) = open_settings(cx, workspace, SettingsTab::Devices);
    for constraint in Constraint::ALL {
        let (route, reason) = constraint.refusal();
        assert_seen(cx, &[&format!("{route}: {reason}")]);
    }
}

#[gpui::test]
fn usage_warns_before_a_shortage(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Usage);
    assert_seen(
        cx,
        &[
            "Affected: FM3K-118 and FM3K-120",
            "Shortfall: Claude allowance, about 30 minutes early",
            "Resets: time unknown",
            "Remedy: move to Codex or wait",
        ],
    );
}
