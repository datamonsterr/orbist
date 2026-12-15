mod common;

use common::{assert_seen, click, open_settings};
use gpui::TestAppContext;
use orbist_desktop::{fixture::FixtureWorkspace, pages::SettingsTab};
#[gpui::test]
fn show_savings_strip(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Usage);
    assert_seen(
        cx,
        &[
            "System 1 savings",
            "Estimated subscription savings · 6.8M tokens",
            "System 1 spend · 890k tokens · $0.14",
            "Orbist + 3 CLIs",
        ],
    );
    click(cx, "Period: 7 days");
    assert_seen(cx, &["Estimated subscription savings · 1.6M tokens"]);
    assert_seen(cx, &["Orbist + 1 CLI"]);
    click(cx, "Savings source: CLI hooks");
    assert_seen(
        cx,
        &[
            "Estimated subscription savings · 80 tokens",
            "System 1 spend · 12 tokens · $0.01",
            "Net · 68 tokens",
            "Claude",
        ],
    );
    click(cx, "Period: 90 days");
    assert_seen(cx, &["Price unknown", "Net incomplete"]);
    click(cx, "Savings source: Orbist");
    assert_seen(cx, &["Net · 16.7M tokens"]);
}
