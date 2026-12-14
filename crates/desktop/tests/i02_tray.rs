mod common;

use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::sources::AutomationSource;
use orbist_desktop::tray::TrayAction;

#[test]
fn the_tray_menu_offers_open_pause_all_and_quit() {
    assert_eq!(
        TrayAction::ALL.map(TrayAction::label),
        ["Open", "Pause all", "Quit"]
    );
    for action in TrayAction::ALL {
        assert_eq!(TrayAction::from_id(action.id()), Some(action));
    }
    assert_eq!(TrayAction::from_id("nothing"), None);
}

#[gpui::test]
fn pause_all_from_the_tray_pauses_every_rule(cx: &mut TestAppContext) {
    let workspace = std::rc::Rc::new(FixtureWorkspace::every_state());
    let (shell, cx) = common::open_with(cx, workspace.clone());
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.tray(TrayAction::PauseAll, window, cx));
    });
    assert_eq!(
        workspace
            .settings_data
            .rules()
            .iter()
            .filter(|rule| rule.state() == "On")
            .count(),
        0
    );
}
