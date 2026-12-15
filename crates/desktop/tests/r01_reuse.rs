mod common;

use common::{assert_seen, composer_focused, open_cards, press, type_into};
use gpui::TestAppContext;
use orbist_desktop::card::{Card, Chip, Figure, Tone, fact, primary};

#[gpui::test]
fn compare_sorcar_components(cx: &mut TestAppContext) {
    let diff = Card::new(
        "diff",
        Chip::Note,
        "Diff in the task worktree",
        "orbist/wt-118",
    )
    .rows(
        "Changes",
        vec![
            fact("src/queue.rs", "+12 -3").tone(Tone::Accent),
            fact("Working directory", "~/work/orbist/wt-118"),
        ],
    )
    .action(primary("Open terminal"));
    let terminal = Card::new("terminal", Chip::Note, "Terminal", "orbist/wt-118")
        .figure(Figure::Command {
            shell: "cargo test queue".to_owned(),
            done_when: "in ~/work/orbist/wt-118".to_owned(),
        })
        .action(primary("Run"));
    let (shell, cx) = open_cards(cx, vec![diff, terminal]);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    assert_seen(
        cx,
        &[
            "src/queue.rs: +12 -3",
            "Working directory: ~/work/orbist/wt-118",
        ],
    );
    press(cx, &common::primary_key("shift-]"));
    assert_seen(cx, &["cargo test queue", "in ~/work/orbist/wt-118"]);
    press(cx, "escape");
    assert!(composer_focused(&shell, cx));
    type_into(cx, "composer keeps focus");
    assert_eq!(
        shell.read_with(cx, orbist_desktop::ui::Shell::composer_text),
        "composer keeps focus"
    );
}
