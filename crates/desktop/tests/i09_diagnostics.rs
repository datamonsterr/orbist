mod common;

use common::{assert_seen, click, open_rows, open_settings, seen};
use gpui::TestAppContext;
use orbist_desktop::card::fact;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::flows::{Build, Observe, build_kind, observe_available};
use orbist_desktop::pages::SettingsTab;

#[test]
fn restrict_observe_builds() {
    assert_eq!(build_kind(true, "0.1.0", false), Build::Development);
    assert_eq!(
        build_kind(false, "0.1.0-nightly.20261217.2", false),
        Build::Alpha
    );
    assert_eq!(build_kind(false, "0.1.0-alpha.1", false), Build::Alpha);
    assert_eq!(build_kind(false, "0.1.0", true), Build::Alpha);
    assert_eq!(build_kind(false, "0.1.0", false), Build::Normal);
    assert!(observe_available(Build::Development, true));
    assert!(observe_available(Build::Alpha, true));
    assert!(!observe_available(Build::Normal, true));
    assert!(!observe_available(Build::Development, false));
    assert!(!observe_available(Build::Alpha, false));
}

#[gpui::test]
fn inspect_observe_session(cx: &mut TestAppContext) {
    let mut observe = Observe::default();
    observe.switch("FM3K-118", 1);
    assert!(observe.apply("FM3K-118", 1, "building"));
    observe.switch("FM3K-120", 2);
    assert!(!observe.apply("FM3K-118", 9, "stale"));
    assert!(observe.apply("FM3K-120", 1, "testing"));
    assert!(!observe.apply("FM3K-120", 1, "duplicate"));
    observe.paused = true;
    assert!(!observe.apply("FM3K-120", 2, "later"));
    assert_eq!(
        (observe.list_selection, observe.detail.as_slice()),
        (2, &["testing".to_owned()][..])
    );
    let rows = vec![fact("Session", &observe.status())];
    let (_, cx) = open_rows(cx, "Observe", rows);
    assert_seen(cx, &["Session: Watching FM3K-120, paused"]);
}

#[gpui::test]
fn observe_is_absent_from_release_builds(cx: &mut TestAppContext) {
    let mut workspace = FixtureWorkspace::sample();
    workspace.settings_data.build = Build::Normal;
    let (_, cx) = open_settings(cx, workspace, SettingsTab::Observe);
    assert!(!seen(cx, "Observe"));
    assert!(!seen(cx, "Session FM3K-112"));
}

#[gpui::test]
fn observe_page_switches_and_pauses(cx: &mut TestAppContext) {
    let mut workspace = FixtureWorkspace::sample();
    workspace.settings_data.build = Build::Alpha;
    let mut trace = orbist_trace::subscribe();
    let (_, cx) = open_settings(cx, workspace, SettingsTab::Observe);
    assert_seen(cx, &["Observe", "Session FM3K-112", "Session FM3K-108"]);
    click(cx, "Session FM3K-108");
    assert_seen(
        cx,
        &[
            "Status: Watching FM3K-108, live at event 1",
            "Turn 1: Fix the failing assertion",
        ],
    );
    click(cx, "Status: Pause");
    assert_seen(cx, &["Status: Watching FM3K-108, paused"]);
    let actions = std::iter::from_fn(|| trace.try_recv().ok())
        .filter(|row| row["event"] == "desktop.setting_action")
        .collect::<Vec<_>>();
    for name in ["watch", "pause_watching"] {
        assert!(actions.iter().any(|row| row["fields"]["action"] == name));
    }
    assert!(!serde_json::json!(actions).to_string().contains("FM3K-108"));
}
