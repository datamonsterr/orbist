mod common;

use common::{assert_seen, open_settings};
use gpui::TestAppContext;
use orbist_desktop::{fixture::FixtureWorkspace, pages::SettingsTab};
#[gpui::test]
fn show_local_fallback(cx: &mut TestAppContext) {
    let workspace = FixtureWorkspace::every_state();
    if let Some(s) = workspace.settings_data.models.borrow_mut().system1.as_mut() {
        s.effective.enabled = true;
        s.project = Some("orbist".into());
        s.outage = true;
    }
    let (_, cx) = open_settings(cx, workspace, SettingsTab::Models);
    assert_seen(
        cx,
        &[
            "Project override · orbist on studio-mac",
            "Providers unavailable · Local rules remain active",
        ],
    );
}
#[gpui::test]
fn show_empty_chain(cx: &mut TestAppContext) {
    let workspace = FixtureWorkspace::every_state();
    if let Some(s) = workspace.settings_data.models.borrow_mut().system1.as_mut() {
        s.effective.enabled = true;
        s.effective.chain.clear();
    }
    let (_, cx) = open_settings(cx, workspace, SettingsTab::Models);
    assert_seen(
        cx,
        &[
            "Decision & extraction chain: Unconfigured",
            "Local rules remain active",
        ],
    );
}
