mod common;

use common::{assert_seen, click, open_cards, open_settings, press, seen};
use gpui::{TestAppContext, px, size};
use orbist_desktop::card::{Card, Chip, StepState, primary, step};
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn accessible_move_status(cx: &mut TestAppContext) {
    let card = Card::new(
        "move",
        Chip::Attention,
        "The move to Studio stalled",
        "Devices",
    )
    .lead("Studio has not answered for 2 minutes. The task stays on this computer.")
    .steps(
        "Move",
        vec![
            step("Checkpoint saved", StepState::Done),
            step("Sending files, 60%", StepState::Failed),
            step("Resume on Studio", StepState::Waiting),
        ],
    )
    .action(primary("Retry the move"));
    let (_, cx) = open_cards(cx, vec![card]);
    cx.simulate_resize(size(px(390.0), px(844.0)));
    assert_seen(
        cx,
        &[
            "Sending files, 60%, failed",
            "Studio has not answered for 2 minutes. The task stays on this computer.",
            "Retry the move, ⏎",
        ],
    );
    let width = cx
        .debug_bounds("Cards, stack view")
        .map(|bounds| bounds.size.width);
    assert!(width.is_some_and(|width| width <= px(390.0)));
}

#[gpui::test]
fn retry_a_stalled_move_from_a_narrow_window(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    cx.simulate_resize(size(px(390.0), px(2400.0)));
    assert_seen(cx, &["Move to home-server: sending files, 60%, stalled"]);
    let width = cx
        .debug_bounds("Move to home-server: Retry the move")
        .map(|bounds| bounds.right());
    assert!(width.is_some_and(|right| right <= px(390.0)));
    click(cx, "Move to home-server: Retry the move");
    assert_seen(cx, &["Move to home-server: arrived"]);
}

#[gpui::test]
fn the_phone_invite_answers_to_its_keys(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Devices);
    press(cx, "alt-x");
    click(cx, "Add a phone");
    assert_seen(
        cx,
        &[
            "Add a phone: Copy link",
            "Add a phone: New code",
            "Add a phone: Revoke",
        ],
    );

    press(cx, "alt-c");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert!(copied.is_some_and(|link| link.starts_with("orbist://join?")));

    press(cx, "alt-x");
    assert!(!seen(cx, "Add a phone: Revoke"));
    press(cx, "alt-n");
    assert!(!seen(cx, "Add a phone: Revoke"));
    click(cx, "Add a phone");
    press(cx, "alt-n");
    assert!(seen(cx, "Add a phone: Revoke"));
}
