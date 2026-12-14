use std::rc::Rc;

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::session::{Focus, Overlay};
use orbist_desktop::ui::{self, Motion, Shell};

fn open(
    cx: &mut TestAppContext,
    workspace: FixtureWorkspace,
) -> (gpui::Entity<Shell>, &mut VisualTestContext) {
    cx.update(ui::init);
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(Rc::new(workspace), Motion::Frozen(0.0), window, cx)
    });
    cx.update(|window, cx| {
        window.activate_window();
        shell.update(cx, |shell, cx| shell.sync_focus(window, cx));
    });
    cx.run_until_parked();
    (shell, cx)
}

fn overlay(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> Option<Overlay> {
    shell.read_with(cx, |shell, _| shell.session().overlay().cloned())
}

fn composer_focused(shell: &gpui::Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| shell.read(cx).composer_is_focused(window, cx))
}

fn primary(keys: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{keys}")
}

#[gpui::test]
fn overlays_open_and_dismiss_by_keyboard_and_restore_focus(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::sample());
    assert!(composer_focused(&shell, cx));
    for (keys, expected) in [
        ("k", Overlay::Search),
        ("j", Overlay::Cards),
        (",", Overlay::Settings),
    ] {
        cx.simulate_keystrokes(&primary(keys));
        assert_eq!(overlay(&shell, cx), Some(expected));
        assert!(!composer_focused(&shell, cx));
        cx.simulate_keystrokes("escape");
        assert_eq!(overlay(&shell, cx), None);
        assert!(composer_focused(&shell, cx), "after {keys}");
    }
}

#[gpui::test]
fn task_detail_opens_from_the_keyboard_and_returns_to_the_crewmate(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::sample());
    cx.simulate_keystrokes("alt-right alt-right enter");
    assert_eq!(
        overlay(&shell, cx),
        Some(Overlay::TaskDetail("ORB-26".to_owned()))
    );
    cx.simulate_keystrokes("escape");
    let focus = shell.read_with(cx, |shell, _| shell.session().focus().clone());
    assert_eq!(focus, Focus::Crew("ORB-26".to_owned()));
    cx.simulate_keystrokes("escape");
    assert!(composer_focused(&shell, cx));
}

#[gpui::test]
fn ctrl_tab_walks_recent_first_mates_until_control_is_released(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::sample());
    cx.simulate_keystrokes("ctrl-tab ctrl-tab");
    cx.simulate_modifiers_change(Modifiers::none());
    let recent = shell.read_with(cx, |shell, _| shell.session().recent().to_vec());
    assert_eq!(recent, ["fieldnotes", "orbist", "global"]);
    cx.simulate_keystrokes("ctrl-tab");
    cx.simulate_modifiers_change(Modifiers::none());
    let active = shell.read_with(cx, |shell, _| shell.session().active().to_owned());
    assert_eq!(active, "orbist");
}

#[gpui::test]
fn the_composer_keeps_one_draft_per_first_mate(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::sample());
    cx.simulate_input("pair the studio");
    cx.simulate_keystrokes("ctrl-tab");
    cx.simulate_modifiers_change(Modifiers::none());
    let shown = cx.update(|_, cx| shell.read(cx).composer_text(cx));
    assert_eq!(shown, "");
    cx.simulate_keystrokes("ctrl-tab");
    cx.simulate_modifiers_change(Modifiers::none());
    let shown = cx.update(|_, cx| shell.read(cx).composer_text(cx));
    assert_eq!(shown, "pair the studio");
}

#[gpui::test]
fn main_actions_are_rendered_with_labels_that_carry_their_keycaps(cx: &mut TestAppContext) {
    let (_shell, cx) = open(cx, FixtureWorkspace::sample());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let labels: &[&'static str] = if cfg!(target_os = "macos") {
        &[
            "Search, ⌘K",
            "Settings, ⌘,",
            "Open cards, ⌘J",
            "Switch first mate, Ctrl+Tab",
        ]
    } else {
        &[
            "Search, Ctrl+K",
            "Settings, Ctrl+,",
            "Open cards, Ctrl+J",
            "Switch first mate, Ctrl+Tab",
        ]
    };
    for label in labels {
        assert!(cx.debug_bounds(label).is_some(), "{label}");
    }
    cx.simulate_keystrokes(&primary("k"));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("Close, Esc").is_some());
}

#[gpui::test]
fn first_run_is_answered_from_the_keyboard(cx: &mut TestAppContext) {
    let (shell, cx) = open(cx, FixtureWorkspace::first_run());
    cx.simulate_keystrokes("right right");
    let choice = shell.read_with(cx, |shell, _| shell.session().first_run_choice());
    assert_eq!(choice, 2);
    cx.simulate_keystrokes("enter");
    assert!(!shell.read_with(cx, |shell, _| shell.session().in_first_run()));
    assert!(composer_focused(&shell, cx));
}
