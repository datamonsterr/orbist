mod common;

use common::{assert_seen, open_cards};
use gpui::{TestAppContext, px, size};
use orbist_desktop::card::{Card, Chip, StepState, primary, step};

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
