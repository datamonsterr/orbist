mod common;

use common::{assert_seen, click, open_settings, seen};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn every_page_offers_a_way_back(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Appearance);
    assert_seen(cx, &["Back to the workspace"]);
    click(cx, "Back to the workspace");
    assert!(!seen(cx, "Settings page"));
}

#[gpui::test]
fn appearance_has_the_boards_sections(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Appearance);
    assert_seen(
        cx,
        &[
            "Language: English",
            "Default card size, Usual chosen",
            "Theme: Make my own",
            "App font: Space Grotesk",
            "Reading font: Same as the app font",
            "Code font: JetBrains Mono",
            "Style: Orbist",
            "Yours: 2 styles",
            "Your own music: Describe your own",
            "Window wash: 40%",
        ],
    );
    click(cx, "Default card size: Wide");
    assert_seen(cx, &["Default card size, Wide chosen"]);
    click(cx, "App font: Change");
    assert_seen(cx, &["App font: System"]);
    click(cx, "Style: Change");
    assert_seen(cx, &["Style: Deep field"]);
    click(cx, "Group crew animation by project, on");
    assert_seen(cx, &["Group crew animation by project, off"]);
}
