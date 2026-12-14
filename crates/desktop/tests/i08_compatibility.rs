mod common;

use common::{assert_seen, open_cards, press};
use gpui::TestAppContext;
use orbist_desktop::card::{Card, Chip, Hotkey, fact, primary, secondary};

#[gpui::test]
fn accessible_reset_scope(cx: &mut TestAppContext) {
    let card = Card::new(
        "reset",
        Chip::Attention,
        "Delete all local data?",
        "Settings",
    )
    .lead("This removes tasks, settings and history on this computer. It cannot be undone.")
    .rows(
        "Scope",
        vec![
            fact("Deleted", "tasks, settings, history"),
            fact("Kept", "your project folders"),
            fact("Migration", "failed on the settings file"),
            fact("Secret", "vault TOKEN=abc123"),
        ],
    )
    .action(primary("Retry migration"))
    .action(secondary("Cancel", Hotkey::Escape));
    let (shell, cx) = open_cards(cx, vec![card]);
    assert_seen(
        cx,
        &[
            "Deleted: tasks, settings, history",
            "Secret: vault TOKEN=••••",
            "Retry migration, ⏎",
            "Cancel, Esc",
        ],
    );
    press(cx, "escape");
    assert!(shell.read_with(cx, |shell, _| shell.session().overlay().is_none()));
}
