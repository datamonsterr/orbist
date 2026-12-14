use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, px,
};

use gpui_component::TitleBar;

use super::Shell;
use super::common::{button, control, dot, heading, icon, keycap, mono, size_of};
use crate::keys::Command;
use crate::keys::{Keymap, labelled};
use crate::settings::{Control, SettingsRow};
use crate::theme;

const GROUPS: [(&str, &[(&str, &str)]); 4] = [
    (
        "You",
        &[
            ("General", "general"),
            ("Appearance", "appearance"),
            ("Keyboard", "keyboard"),
            ("Panels", "panels"),
        ],
    ),
    (
        "Work",
        &[
            ("Projects", "projects"),
            ("Intelligence", "intelligence"),
            ("Runbooks", "runbooks"),
            ("Automation", "automation"),
        ],
    ),
    (
        "Connections",
        &[
            ("Integrations", "integrations"),
            ("Secrets", "secrets"),
            ("Devices", "devices"),
        ],
    ),
    ("Records", &[("Usage", "usage")]),
];

fn navigation(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let chosen = if shell.keyboard_page {
        "Keyboard"
    } else {
        "General"
    };
    let groups = GROUPS.into_iter().map(|(name, tabs)| {
        let tabs = tabs
            .iter()
            .map(|(tab, glyph)| {
                let current = *tab == chosen;
                button(*tab, *tab)
                    .role(Role::Tab)
                    .aria_selected(current)
                    .justify_start()
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .text_size(size_of(13.5))
                    .text_color(if current {
                        theme::text()
                    } else {
                        theme::quiet()
                    })
                    .bg(if current {
                        theme::raised()
                    } else {
                        theme::clear()
                    })
                    .child(icon(
                        glyph,
                        15.0,
                        if current {
                            theme::accent()
                        } else {
                            theme::quiet()
                        },
                    ))
                    .child(*tab)
                    .children((*tab == "Devices").then(|| dot(theme::ember(), 6.0)))
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.keyboard_page = *tab == "Keyboard";
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().px(px(10.0)).pb(px(6.0)).child(heading(name)))
            .children(tabs)
    });
    div()
        .w(px(200.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(
            control("find-setting", Role::SearchInput, "Find a setting, /")
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(34.0))
                .px(px(10.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme::hairline_strong())
                .bg(theme::surface())
                .text_size(size_of(13.0))
                .text_color(theme::quiet())
                .child(icon("search", 14.0, theme::quiet()))
                .child(div().flex_1().child("Find a setting"))
                .child(keycap("/")),
        )
        .children(groups)
        .into_any_element()
}

fn switch(label: &str, on: bool) -> AnyElement {
    let state = if on { "on" } else { "off" };
    control(
        gpui::SharedString::from(format!("switch-{label}")),
        Role::Switch,
        format!("{label}, {state}"),
    )
    .flex_none()
    .w(px(34.0))
    .h(px(20.0))
    .rounded_full()
    .border_1()
    .border_color(if on {
        theme::accent()
    } else {
        theme::hairline_strong()
    })
    .bg(if on {
        theme::accent_fill()
    } else {
        theme::hover()
    })
    .flex()
    .items_center()
    .px(px(2.0))
    .justify_start()
    .children(on.then(|| div().flex_1()))
    .child(div().size(px(14.0)).rounded_full().bg(if on {
        theme::accent()
    } else {
        theme::quiet()
    }))
    .into_any_element()
}

fn control_of(row: &SettingsRow) -> Vec<AnyElement> {
    let text = |value: &str| mono(value.to_owned(), 12.0).text_color(theme::muted());
    match &row.control {
        Control::Switch(on) => vec![switch(&row.label, *on)],
        Control::Value(value) => vec![text(value).into_any_element()],
        Control::Segmented { options, picked } => {
            let options = options.iter().enumerate().map(|(index, option)| {
                let current = index == *picked;
                button(
                    gpui::SharedString::from(format!("{}-{option}", row.label)),
                    format!("{}: {option}", row.label),
                )
                .h(px(26.0))
                .px(px(10.0))
                .text_size(size_of(12.5))
                .bg(if current {
                    theme::hover()
                } else {
                    theme::clear()
                })
                .text_color(if current {
                    theme::text()
                } else {
                    theme::quiet()
                })
                .child(option.clone())
            });
            vec![
                div()
                    .flex()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme::hairline())
                    .children(options)
                    .into_any_element(),
            ]
        }
        Control::Link { action, value } => {
            let link = button(
                gpui::SharedString::from(format!("link-{}", row.label)),
                format!("{}: {action}", row.label),
            )
            .px(px(6.0))
            .h(px(28.0))
            .text_size(size_of(13.0))
            .text_color(theme::muted())
            .child(action.clone())
            .child(icon("chevron", 12.0, theme::quiet()))
            .into_any_element();
            value
                .as_deref()
                .map(|value| text(value).into_any_element())
                .into_iter()
                .chain([link])
                .collect()
        }
        Control::Button { action, danger } => {
            let color = if *danger {
                theme::lava()
            } else {
                theme::text()
            };
            vec![
                button(
                    gpui::SharedString::from(format!("button-{}", row.label)),
                    format!("{}: {action}", row.label),
                )
                .h(px(30.0))
                .px(px(14.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(if *danger {
                    theme::danger_edge()
                } else {
                    theme::hairline_strong()
                })
                .text_size(size_of(13.0))
                .text_color(color)
                .child(action.clone())
                .into_any_element(),
            ]
        }
    }
}

fn setting(row: &SettingsRow, first: bool) -> AnyElement {
    let danger = matches!(row.control, Control::Button { danger: true, .. });
    let mut line = div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .min_h(px(52.0))
        .px(px(16.0))
        .py(px(8.0))
        .child(icon(
            row.icon,
            16.0,
            if danger {
                theme::lava()
            } else {
                theme::quiet()
            },
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(size_of(14.0))
                        .text_color(if danger { theme::lava() } else { theme::text() })
                        .child(row.label.clone()),
                )
                .children(row.hint.clone().map(|hint| {
                    div()
                        .text_size(size_of(12.5))
                        .text_color(theme::quiet())
                        .child(hint)
                })),
        )
        .children(row.keycap.clone().map(keycap));
    if !first {
        line = line.border_t_1().border_color(theme::hairline_faint());
    }
    line.children(control_of(row)).into_any_element()
}

fn organization() -> AnyElement {
    control(
        "organization",
        Role::Label,
        "Set by your organization, 2 settings",
    )
    .flex()
    .items_center()
    .gap(px(10.0))
    .h(px(40.0))
    .px(px(16.0))
    .rounded(px(12.0))
    .border_1()
    .border_color(theme::hairline())
    .text_size(size_of(13.0))
    .child(icon("building", 15.0, theme::quiet()))
    .child(div().flex_1().child("Set by your organization"))
    .child(mono("2 settings", 12.0).text_color(theme::muted()))
    .into_any_element()
}

fn keyboard(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let rows = Command::ALL.into_iter().map(|command| {
        let recording = shell.recording == Some(command);
        let cap = if recording {
            "press keys".to_owned()
        } else {
            shell.keymap.keycap(command)
        };
        let act = |id: &'static str, name: &str| {
            button((id, command as usize), labelled(name, command.name()))
                .h(px(26.0))
                .px(px(8.0))
                .text_size(size_of(12.0))
                .text_color(theme::muted())
                .child(name.to_owned())
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_h(px(36.0))
            .px(px(16.0))
            .child(
                control(
                    ("binding", command as usize),
                    Role::Label,
                    format!("{}: {cap}", command.name()),
                )
                .flex_1()
                .flex()
                .justify_between()
                .text_size(size_of(13.0))
                .child(command.name())
                .child(keycap(cap)),
            )
            .child(
                act("record", "Record").on_click(cx.listener(move |shell, _, window, cx| {
                    shell.recording = Some(command);
                    shell.root_focus.focus(window, cx);
                    cx.notify();
                })),
            )
            .child(
                act("remove", "Remove").on_click(cx.listener(move |shell, _, window, cx| {
                    shell.remove_key(command, window, cx);
                })),
            )
            .child(
                act("reset", "Reset").on_click(cx.listener(move |shell, _, window, cx| {
                    let _always_resets = shell.reset_key(command, window, cx);
                })),
            )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            control("scope", Role::Label, Keymap::SCOPE)
                .text_size(size_of(13.0))
                .text_color(theme::quiet())
                .child(Keymap::SCOPE),
        )
        .children(shell.collision.clone().map(|text| {
            control("collision", Role::Alert, text.clone())
                .text_size(size_of(13.0))
                .text_color(theme::ember())
                .child(text)
        }))
        .child(
            div()
                .rounded(px(12.0))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::surface())
                .children(rows),
        )
        .into_any_element()
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let sections = shell.workspace.general_settings().iter().map(|section| {
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().pl(px(4.0)).child(heading(&section.name)))
            .child(
                div()
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme::hairline())
                    .bg(theme::surface())
                    .children(
                        section
                            .rows
                            .iter()
                            .enumerate()
                            .map(|(index, row)| setting(row, index == 0)),
                    ),
            )
    });
    let header = TitleBar::new().h(px(40.0)).pl(px(14.0)).child(
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().text_size(size_of(13.0)).child("Settings"))
            .child(
                button("close-settings", Command::Dismiss.accessible_label())
                    .p(px(4.0))
                    .child(keycap(Command::Dismiss.keycap()))
                    .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx))),
            ),
    );
    let content = div()
        .w(px(760.0))
        .flex()
        .flex_col()
        .gap(px(28.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(size_of(28.0))
                        .child(if shell.keyboard_page {
                            "Keyboard"
                        } else {
                            "General"
                        }),
                )
                .child(
                    div()
                        .text_size(size_of(13.0))
                        .text_color(theme::quiet())
                        .child(if shell.keyboard_page {
                            "Change, remove or reset any shortcut."
                        } else {
                            "How Orbist starts, talks and keeps its files."
                        }),
                ),
        )
        .children(if shell.keyboard_page {
            vec![keyboard(shell, cx)]
        } else {
            std::iter::once(organization())
                .chain(sections.map(IntoElement::into_any_element))
                .collect()
        });
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(header)
        .child(
            div()
                .id("settings-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .justify_center()
                .items_start()
                .gap(px(40.0))
                .py(px(32.0))
                .child(navigation(shell, cx))
                .child(content),
        )
        .into_any_element()
}
