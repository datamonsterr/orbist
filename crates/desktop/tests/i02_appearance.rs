mod common;

use common::{click, open_settings, show_settings};
use gpui::TestAppContext;
use orbist_desktop::deck::CardSize;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;
use orbist_desktop::theme;

#[gpui::test]
fn the_chosen_card_size_font_and_style_are_applied(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Appearance);
    assert_eq!(theme::sans(), "Space Grotesk");
    click(cx, "Default card size: Wide");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.deck().size()),
        CardSize::Wide
    );
    click(cx, "App font: Change");
    assert_eq!(theme::sans(), ".SystemUIFont");
    click(cx, "Reading font: Change");
    assert_eq!(theme::reading(), "Source Serif 4");
    click(cx, "Code font: Change");
    assert_eq!(theme::mono(), "Fira Code");
    let before = theme::void();
    click(cx, "Style: Change");
    assert_ne!(theme::void(), before);
    show_settings(&shell, cx, SettingsTab::Appearance);
    assert_eq!(theme::mono(), "Fira Code");
}
