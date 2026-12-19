mod common;

use common::{assert_seen, click, open_settings, press};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::locale::{LOCALES, shown};
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn changing_the_language_translates_the_screen_and_comes_back(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Appearance);
    assert_seen(cx, &["Back to the workspace", "Language: English"]);
    press(cx, "tab");
    press(cx, "tab");
    press(cx, "enter");
    for &(name, code) in LOCALES.iter().skip(1) {
        assert_eq!(&*rust_i18n::locale(), code);
        assert_seen(cx, &[shown("Back to the workspace")]);
        assert_seen(cx, &[&format!("{}: {name}", shown("Language"))]);
        click(cx, shown("Language: Change"));
    }
    assert_eq!(&*rust_i18n::locale(), "en");
    assert_seen(cx, &["Back to the workspace", "Language: English"]);
}
