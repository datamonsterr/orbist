mod common;

use common::{assert_seen, keycap, open, open_cards, press, primary_key, seen};
use gpui::TestAppContext;
use orbist_desktop::cases;
use orbist_desktop::deck::CardView;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::keys::{Command, Keymap};
use orbist_desktop::session::{Overlay, Stage};

#[test]
fn card_tools_have_their_own_keys() {
    let keymap = Keymap::default();
    let taken: std::collections::HashSet<_> = Command::ALL
        .into_iter()
        .filter_map(|command| keymap.keystroke(command))
        .collect();
    assert_eq!(taken.len(), Command::ALL.len());
    assert!(!taken.contains(&primary_key("shift-m")));
}

#[gpui::test]
fn put_every_card_aside_from_the_list(cx: &mut TestAppContext) {
    let (shell, cx) = open_cards(cx, vec![cases::sign_in(), cases::merge()]);
    press(cx, "alt-1");
    assert_seen(cx, &["List row: Claude needs you to sign in"]);
    assert!(!seen(cx, "Figure: rows"));
    press(
        cx,
        &Command::PutAllAside.default_keystroke().replace('+', " "),
    );
    assert_seen(cx, &["Put aside: 2"]);
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.deck().visible(&shell.cards()).len(), 0);
    });
}

#[gpui::test]
fn conversation_shows_compact_rows(cx: &mut TestAppContext) {
    let (shell, cx) = open_cards(cx, vec![cases::questions()]);
    press(cx, &primary_key("1"));
    press(cx, "alt-3");
    assert_seen(
        cx,
        &[
            "Everything",
            "Cards only",
            "A few questions before the plan, Chose ‘Linux first’",
        ],
    );
    assert!(!seen(cx, "Figure: steps"));
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.deck().view, CardView::Conversation);
    });
}

#[gpui::test]
fn record_tabs_answer_to_number_keys(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::every_state());
    press(cx, &primary_key("b"));
    assert_seen(cx, &["Waiting: 2", "Show all, W"]);
    press(cx, "enter");
    assert_seen(cx, &["Info, 1", "Browser, 7", "Plan"]);
    press(cx, "2");
    assert_seen(cx, &["Timeline"]);
    assert!(!seen(cx, "Plan"));
    press(cx, "7");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.session().stage().clone()),
        Stage::Browser
    );
    assert_seen(
        cx,
        &[
            "Built-in browser",
            "Take control",
            "Stop browser",
            "Back to the card, Esc",
        ],
    );
}

#[gpui::test]
fn take_and_return_browser_control(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::every_state());
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(Stage::Browser, window, cx);
        });
    });
    let take = common::center_of(cx, "Take control");
    cx.simulate_click(take, gpui::Modifiers::none());
    assert_seen(cx, &["Return control"]);
}

#[gpui::test]
fn knowledge_has_graph_and_inspector(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::every_state());
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.show_stage(Stage::Knowledge, window, cx);
        });
    });
    assert_seen(
        cx,
        &[
            "Knowledge graph",
            "Inspector",
            "Ask about this, ⏎",
            "Reset view, 0",
        ],
    );
}

#[gpui::test]
fn viewer_covers_the_window_with_zoom_keys(cx: &mut TestAppContext) {
    let (shell, cx) = open_cards(cx, vec![cases::evidence_card()]);
    press(cx, "enter");
    assert_seen(
        cx,
        &[
            "Picture viewer",
            "Fit, 0",
            "Previous picture",
            "Next picture",
        ],
    );
    press(cx, "+");
    assert_seen(cx, &["Zoom 125%"]);
    press(cx, &primary_key("="));
    assert_seen(cx, &["Zoom 150%"]);
    assert_eq!(cx.update(|window, _| f32::from(window.rem_size())), 16.0);
    press(cx, "0");
    assert_seen(cx, &["Zoom 100%"]);
    press(cx, "escape");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.session().overlay().cloned()),
        Some(Overlay::Cards)
    );
}

#[gpui::test]
fn preview_speed_is_playable(cx: &mut TestAppContext) {
    let (_, cx) = open_cards(cx, vec![cases::prototype()]);
    let keep = format!("Keep 1.8s, {}+⏎", keycap("x").trim_end_matches("+X"));
    assert_seen(cx, &["Speed 1.8s", &keep]);
    let fast = common::center_of(cx, "Speed stop 1.0s");
    cx.simulate_click(fast, gpui::Modifiers::none());
    assert_seen(cx, &["Speed 1.0s"]);
}

#[gpui::test]
fn keyboard_page_groups_and_opens_the_chosen_row(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::every_state());
    press(cx, &primary_key(","));
    cx.update(|_, cx| {
        shell.update(cx, orbist_desktop::ui::Shell::show_keyboard_page);
    });
    assert_seen(cx, &["Talking", "Cards", "Tasks", "Windows", "Search keys"]);
    assert_seen(cx, &["Record, Search", "Remove, Search", "Reset, Search"]);
    assert!(!seen(cx, "Record, Open cards"));
}

#[gpui::test]
fn card_size_steps(cx: &mut TestAppContext) {
    let (_, cx) = open_cards(cx, vec![cases::sign_in()]);
    assert_seen(
        cx,
        &["Usual size", "Wide size", "Full size", "Maximized size"],
    );
    let find = format!("Find in this card, {}", keycap("f"));
    let narrow = common::center_of(cx, &find);
    common::click(cx, "Full size");
    assert!(common::center_of(cx, &find).x < narrow.x);
    common::click(cx, "Maximized size");
    let smaller = format!("Smaller, {}", keycap("shift-e"));
    assert_seen(cx, &[&smaller]);
}

#[gpui::test]
fn allowance_is_drawn_as_bars(cx: &mut TestAppContext) {
    let (_, cx) = open_cards(cx, vec![cases::allowance()]);
    assert_seen(cx, &["Allowance bar: Claude", "Allowance bar: Codex"]);
}

#[gpui::test]
fn required_action_runs_in_terminal_first(cx: &mut TestAppContext) {
    let card = cases::required_action();
    assert_eq!(
        card.primary_action().map(|action| action.label.as_str()),
        Some("Run in Terminal")
    );
    let (shell, cx) = open_cards(cx, vec![card]);
    let run = format!("Run in Terminal, {}", keycap("r"));
    assert_seen(
        cx,
        &[
            &run,
            "Why you: It needs this Mac's keychain; the crew cannot reach it.",
            "Target: this computer, in the folder orbist",
            "Copy command",
        ],
    );
    common::click(cx, "Copy command");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("pnpm codesign:local"));
    press(cx, &primary_key("r"));
    shell.read_with(cx, |shell, _| {
        assert_eq!(
            shell.deck().answer("required"),
            Some(orbist_desktop::deck::Answer::Action(0))
        );
    });
}

#[gpui::test]
fn merge_card_splits_the_steps_after_merging(cx: &mut TestAppContext) {
    let (_, cx) = open_cards(cx, vec![cases::merge()]);
    let merge = format!("Merge when checks pass, {}", keycap("enter"));
    assert_seen(
        cx,
        &[
            &merge,
            "After merging, you need to",
            "After merging, the crew starts",
            "Steps only you can do",
            "Run in Terminal",
            "only you · 1 step",
            "the crew cannot see it",
        ],
    );
}

#[gpui::test]
fn guide_questions_step_back_and_forth(cx: &mut TestAppContext) {
    let (_, cx) = open_cards(cx, vec![cases::questions()]);
    assert_seen(
        cx,
        &[
            "Decision, A few questions before the plan",
            "Question 1 of 3",
            "Which platforms matter first?: Not answered",
        ],
    );
    assert!(!seen(cx, "Question 1 of 3: which platforms matter first?"));
    common::click(cx, "Next question");
    assert_seen(cx, &["Question 2 of 3"]);
    assert!(!seen(cx, "Linux first, Ctrl+1"));
    common::click(cx, "Previous question");
    assert_seen(cx, &["Question 1 of 3"]);
}

#[gpui::test]
fn tradeoff_names_its_axes_and_choice(cx: &mut TestAppContext) {
    let (_, cx) = open_cards(cx, vec![cases::tradeoff()]);
    assert_seen(
        cx,
        &[
            "Axis: speed",
            "Axis: safety",
            "Recommended: SQLite, speed 0.6, safety 0.8",
            "Trait: durable, one local file",
        ],
    );
}

#[gpui::test]
fn greeting_offers_three_starts(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::greeting());
    assert_seen(
        cx,
        &[
            "First mate",
            "Work in a folder on my computer, 1",
            "Build something new, 2",
            "Find something out, 3",
            "Move my projects over",
        ],
    );
    common::click(cx, "Build something new, 2");
    let text = cx.update(|_, cx| shell.read(cx).composer_text(cx));
    assert_eq!(text, "Build something new");
}

#[gpui::test]
fn each_attention_card_draws_its_figure_and_its_fix(cx: &mut TestAppContext) {
    for (card, figure, actions) in [
        (
            cases::sign_in(),
            "Figure: sign-in",
            &["Sign in", "Keep waiting"][..],
        ),
        (
            cases::turn_failed(),
            "Figure: log",
            &["Retry", "Discard"][..],
        ),
        (
            cases::stalled(),
            "Figure: timeline",
            &["Nudge", "Discard", "Back to backlog"][..],
        ),
    ] {
        let labels: Vec<_> = card
            .actions
            .iter()
            .map(|action| action.label.as_str())
            .collect();
        assert_eq!(labels.len(), actions.len(), "{}", card.id);
        for action in actions {
            assert!(labels.contains(action), "{} {action}", card.id);
        }
        let lead = card.lead.clone();
        let (_, cx) = open_cards(cx, vec![card]);
        assert_seen(cx, &[figure, &lead]);
    }
}
