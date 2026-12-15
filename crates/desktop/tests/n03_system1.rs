mod common;

use common::{assert_seen, click, open_settings, show_settings};
use gpui::TestAppContext;
use orbist_desktop::{fixture::FixtureWorkspace, pages::SettingsTab};

#[gpui::test]
fn edit_decisions(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Models);
    assert_seen(
        cx,
        &[
            "System 1 & Decisions",
            "Computer · studio-mac",
            "Applied revision 4",
            "CLI coverage · Claude, Codex, OpenCode",
        ],
    );
    click(
        cx,
        "Decision & extraction chain: Clef → Clairic → Jev → Cheapest slotted",
    );
    click(
        cx,
        "Decision & extraction chain option: Jev → Clef → Cheapest slotted",
    );
    click(cx, "Standalone CLI hooks, on");
    show_settings(&shell, cx, SettingsTab::Usage);
    show_settings(&shell, cx, SettingsTab::Models);
    assert_seen(
        cx,
        &[
            "Decision & extraction chain: Jev → Clef → Cheapest slotted",
            "Applied revision 4 · Pending revision 6",
            "Applied chain · Clef → Clairic → Jev → Cheapest slotted",
            "Standalone CLI hooks, off",
            "Hidden skill routing, on",
            "Tool-output compression, on",
            "MCP tool-list pruning, on",
            "Terse instruction preset, off",
        ],
    );
    for (label, was, now) in [
        ("Hidden skill routing", "on", "off"),
        ("Tool-output compression", "on", "off"),
        ("MCP tool-list pruning", "on", "off"),
        ("Terse instruction preset", "off", "on"),
    ] {
        click(cx, &format!("{label}, {was}"));
        assert_seen(cx, &[&format!("{label}, {now}")]);
    }
}

#[gpui::test]
fn edit_by_keyboard(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Models);
    for key in ["tab", "tab", "enter"] {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        common::press(cx, key);
    }
    assert_seen(
        cx,
        &[
            "Hidden skill routing, off",
            "Applied revision 4 · Pending revision 5",
        ],
    );
}
