mod common;

use common::{
    MINIMUM_WINDOW, assert_seen, center_of, click, escaping, laid_out, open_settings, overlay,
    press, repeated_glyphs, seen,
};
use gpui::{Bounds, Modifiers, MouseButton, TestAppContext, point, px, size};
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::{Crumb, SettingsTab};
use orbist_desktop::session::Overlay;

fn depth(tab: SettingsTab) -> usize {
    match tab {
        SettingsTab::General
        | SettingsTab::Appearance
        | SettingsTab::Keyboard
        | SettingsTab::Panels
        | SettingsTab::Projects
        | SettingsTab::Intelligence
        | SettingsTab::Usage
        | SettingsTab::Runbooks
        | SettingsTab::Automation
        | SettingsTab::Integrations
        | SettingsTab::Secrets
        | SettingsTab::Devices
        | SettingsTab::Observe => 2,
        SettingsTab::ProjectPage(_)
        | SettingsTab::Models
        | SettingsTab::Routing
        | SettingsTab::Limits
        | SettingsTab::AutomationRule(_)
        | SettingsTab::PersonalCloud
        | SettingsTab::DeviceHealth(_)
        | SettingsTab::MachineSetup(_) => 3,
    }
}

fn every_tab() -> Vec<SettingsTab> {
    vec![
        SettingsTab::General,
        SettingsTab::Appearance,
        SettingsTab::Keyboard,
        SettingsTab::Panels,
        SettingsTab::Projects,
        SettingsTab::ProjectPage(0),
        SettingsTab::Intelligence,
        SettingsTab::Models,
        SettingsTab::Routing,
        SettingsTab::Limits,
        SettingsTab::Usage,
        SettingsTab::Runbooks,
        SettingsTab::Automation,
        SettingsTab::AutomationRule(0),
        SettingsTab::Integrations,
        SettingsTab::Secrets,
        SettingsTab::Devices,
        SettingsTab::PersonalCloud,
        SettingsTab::DeviceHealth(1),
        SettingsTab::DeviceHealth(4),
        SettingsTab::MachineSetup(1),
        SettingsTab::Observe,
    ]
}

#[test]
fn every_page_declares_a_path_of_two_or_three_levels() {
    for tab in every_tab() {
        let path = tab.path();
        assert_eq!(path.len(), depth(tab), "{tab:?}");
        assert_eq!(
            path.first().map(|(_, target)| *target),
            Some(SettingsTab::General)
        );
        assert_eq!(path.last().map(|(_, target)| *target), Some(tab));
        assert_eq!(path.get(1).map(|(_, target)| *target), Some(tab.group()));
        let parent = (depth(tab) == 3).then(|| tab.group());
        assert_eq!(tab.parent(), parent, "{tab:?}");
    }
}

#[test]
fn the_path_names_each_level() {
    let names = |tab: SettingsTab| {
        tab.path()
            .into_iter()
            .map(|(crumb, _)| match crumb {
                Crumb::Named(name) => name.to_owned(),
                Crumb::Detail => "detail".to_owned(),
            })
            .collect::<Vec<_>>()
            .join(" / ")
    };
    assert_eq!(
        names(SettingsTab::PersonalCloud),
        "Settings / Devices / Personal cloud"
    );
    assert_eq!(
        names(SettingsTab::DeviceHealth(1)),
        "Settings / Devices / detail"
    );
    assert_eq!(
        names(SettingsTab::Limits),
        "Settings / Intelligence / Limits"
    );
    assert_eq!(names(SettingsTab::General), "Settings / General");
}

#[test]
fn fixed_children_sit_one_level_below_their_section() {
    for tab in every_tab() {
        for child in tab.children() {
            assert_eq!(child.parent(), Some(tab));
        }
    }
    assert_eq!(SettingsTab::Intelligence.children().len(), 3);
    assert_eq!(
        SettingsTab::Devices.children(),
        [SettingsTab::PersonalCloud]
    );
}

#[gpui::test]
fn the_header_shows_the_whole_path_with_links_above_the_page(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::DeviceHealth(1));
    assert_seen(
        cx,
        &[
            "Back: Settings",
            "Back: Devices",
            "Current page: studio-mac",
        ],
    );
    assert!(!seen(cx, "Back: studio-mac"));
    click(cx, "Back: Devices");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.settings_tab()),
        SettingsTab::Devices
    );
    assert_seen(cx, &["Current page: Devices"]);
    click(cx, "Back: Settings");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.settings_tab()),
        SettingsTab::General
    );
}

#[gpui::test]
fn escape_goes_up_exactly_one_level(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Limits);
    press(cx, "escape");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.settings_tab()),
        SettingsTab::Intelligence
    );
    assert_eq!(overlay(&shell, cx), Some(Overlay::Settings));
    press(cx, "escape");
    assert_eq!(overlay(&shell, cx), None);
}

#[gpui::test]
fn escape_leaves_a_project_page_for_the_list(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(
        cx,
        FixtureWorkspace::every_state(),
        SettingsTab::ProjectPage(1),
    );
    press(cx, "escape");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.settings_tab()),
        SettingsTab::Projects
    );
}

#[gpui::test]
fn the_sidebar_lists_children_and_the_open_detail(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Models);
    assert_seen(
        cx,
        &[
            "Intelligence: Models",
            "Intelligence: Routing",
            "Intelligence: Limits",
        ],
    );
    assert!(!seen(cx, "Devices: Personal cloud"));
    common::show_settings(&shell, cx, SettingsTab::Devices);
    assert_seen(cx, &["Devices: Personal cloud"]);
    assert!(!seen(cx, "Devices: studio-mac"));
    common::show_settings(&shell, cx, SettingsTab::DeviceHealth(1));
    assert_seen(cx, &["Devices: Personal cloud", "Devices: studio-mac"]);
    common::show_settings(&shell, cx, SettingsTab::Appearance);
    assert!(!seen(cx, "Devices: Personal cloud"));
}

#[gpui::test]
fn a_computer_row_opens_by_click_and_enter_and_the_menu_stays_apart(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    let tab =
        |cx: &mut gpui::VisualTestContext| shell.read_with(cx, |shell, _| shell.settings_tab());
    click(cx, "studio-mac: More");
    assert_eq!(tab(cx), SettingsTab::Devices);
    assert_seen(cx, &["studio-mac: Restart Orbist"]);
    click(cx, "studio-mac: More");
    assert_eq!(tab(cx), SettingsTab::Devices);

    click(cx, "studio-mac: Health and history");
    assert_eq!(tab(cx), SettingsTab::DeviceHealth(1));

    common::show_settings(&shell, cx, SettingsTab::Devices);
    let at = center_of(cx, "home-server: Health and history");
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(
        point(px(5.0), px(5.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert_eq!(tab(cx), SettingsTab::Devices);
    press(cx, "enter");
    assert_eq!(tab(cx), SettingsTab::DeviceHealth(2));
}

#[gpui::test]
fn a_phone_row_opens_its_own_detail_page(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    assert!(!seen(cx, "iPhone: Health and history"));
    click(cx, "iPhone: Phone details");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.settings_tab()),
        SettingsTab::DeviceHealth(4)
    );
    assert_seen(
        cx,
        &[
            "Current page: iPhone",
            "Status · Up to date",
            "Last contact · Unknown",
            "Device approval and revocation",
            "iPhone: Allow device approval and revocation",
            "iPhone: Disable device approval and revocation",
            "iPhone: Remove",
        ],
    );
    press(cx, "escape");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.settings_tab()),
        SettingsTab::Devices
    );
}

#[gpui::test]
fn escape_leaves_a_computer_page_after_a_control_was_used(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    click(cx, "studio-mac: Health and history");
    click(cx, "Drain");
    press(cx, "escape");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.settings_tab()),
        SettingsTab::Devices
    );
}

#[gpui::test]
fn add_a_phone_opens_a_dialog_that_closes_by_button_and_escape(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    let focused = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| shell.read(cx).window_is_focused(window))
    };
    assert!(!seen(cx, "Add a phone: dialog"));
    click(cx, "Add a phone");
    assert_seen(
        cx,
        &[
            "Add a phone: dialog",
            "Add a phone: Copy link",
            "Add a phone: New code",
            "Add a phone: Revoke",
            "Close",
        ],
    );
    click(cx, "Add a phone: New code");
    assert_seen(cx, &["Add a phone: dialog"]);
    click(cx, "Close");
    assert!(!seen(cx, "Add a phone: dialog"));
    assert!(focused(cx));

    click(cx, "Add a phone");
    assert_seen(cx, &["Add a phone: dialog"]);
    press(cx, "escape");
    assert!(!seen(cx, "Add a phone: dialog"));
    assert_eq!(overlay(&shell, cx), Some(Overlay::Settings));
    assert!(focused(cx));

    click(cx, "Add a phone");
    click(cx, "Add a phone: Revoke");
    assert!(!seen(cx, "Add a phone: dialog"));
}

#[gpui::test]
fn first_mates_say_what_to_do_when_there_are_none(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(
        cx,
        FixtureWorkspace::sample().without_first_mates(),
        SettingsTab::Devices,
    );
    assert_seen(cx, &["No first mates yet", "Add a project"]);
    click(cx, "Add a project");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.settings_tab()),
        SettingsTab::Projects
    );
}

#[gpui::test]
fn first_mates_keep_their_actions_when_the_board_has_them(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Devices);
    assert_seen(cx, &["Home first mate: Take over"]);
    assert!(!seen(cx, "No first mates yet"));
}

#[gpui::test]
fn every_page_title_equals_the_last_breadcrumb_item(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::General);
    let mut problems = Vec::new();
    for tab in every_tab() {
        common::show_settings(&shell, cx, tab);
        let labels: Vec<String> = laid_out(cx).into_iter().map(|(label, _)| label).collect();
        let titles: Vec<&str> = labels
            .iter()
            .filter_map(|label| label.strip_prefix("title:"))
            .collect();
        match titles.as_slice() {
            [title] => {
                if !labels.contains(&format!("Current page: {title}")) {
                    problems.push(format!("{tab:?}: title {title:?} is not the last crumb"));
                }
            }
            other => problems.push(format!("{tab:?}: titles {other:?}")),
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[gpui::test]
fn every_settings_card_gives_every_setting_its_own_icon(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Limits);
    let mut problems = Vec::new();
    for tab in every_tab() {
        common::show_settings(&shell, cx, tab);
        let items = laid_out(cx);
        let glyphs = items
            .iter()
            .filter(|(label, _)| label.starts_with("glyph:"))
            .count();
        if tab == SettingsTab::Limits {
            assert!(glyphs >= 13, "{tab:?}: {glyphs} row icons");
        }
        problems.extend(
            orbist_desktop::ui::probe::missing_icons()
                .into_iter()
                .map(|name| format!("{tab:?}: no embedded icon {name}")),
        );
        problems.extend(
            repeated_glyphs(&items)
                .into_iter()
                .map(|repeat| format!("{tab:?}: {repeat}")),
        );
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[gpui::test]
fn long_content_stays_inside_its_card_and_the_column(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(cx, FixtureWorkspace::crowded(), SettingsTab::General);
    let mut problems = Vec::new();
    for tab in every_tab() {
        common::show_settings(&shell, cx, tab);
        for (width, height) in [(1440.0, 6000.0), (MINIMUM_WINDOW.0, 9000.0)] {
            cx.simulate_resize(size(px(width), px(height)));
            problems.extend(common::containment_problems(
                cx,
                &format!("{tab:?} at {width}x{height}"),
            ));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn the_containment_check_reports_text_outside_its_card() {
    let bounds =
        |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let column = bounds(100.0, 50.0, 760.0, 900.0);
    let fine = vec![
        ("card-1".to_owned(), bounds(100.0, 100.0, 760.0, 100.0)),
        ("text:fine".to_owned(), bounds(120.0, 120.0, 300.0, 20.0)),
    ];
    assert_eq!(escaping(&fine, column), Vec::<String>::new());
    let mut broken = fine;
    broken.push(("text:long".to_owned(), bounds(120.0, 150.0, 900.0, 20.0)));
    let problems = escaping(&broken, column);
    assert_eq!(problems.len(), 2, "{problems:?}");
    broken.pop();
    broken.push(("card-2".to_owned(), bounds(100.0, 300.0, 300.0, 100.0)));
    broken.push(("text:wide".to_owned(), bounds(110.0, 320.0, 500.0, 20.0)));
    assert_eq!(escaping(&broken, column).len(), 1);
}
