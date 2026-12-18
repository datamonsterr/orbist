use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use gpui_component::TitleBar;

use super::Shell;
use super::boards::{self, Head};
use super::common::{button, control, dot, heading, icon, keycap, mono, size_of};
use crate::keys::Command;
use crate::keys::labelled;
use crate::pages::{Intent, SettingsTab};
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

const PLAIN_TABS: [(&str, SettingsTab); 13] = [
    ("General", SettingsTab::General),
    ("Appearance", SettingsTab::Appearance),
    ("Keyboard", SettingsTab::Keyboard),
    ("Panels", SettingsTab::Panels),
    ("Projects", SettingsTab::Projects),
    ("Intelligence", SettingsTab::Intelligence),
    ("Runbooks", SettingsTab::Runbooks),
    ("Automation", SettingsTab::Automation),
    ("Integrations", SettingsTab::Integrations),
    ("Secrets", SettingsTab::Secrets),
    ("Devices", SettingsTab::Devices),
    ("Usage", SettingsTab::Usage),
    ("Observe", SettingsTab::Observe),
];

#[cfg(any(debug_assertions, feature = "alpha"))]
fn developer_group(
    shell: &Shell,
) -> Option<(&'static str, &'static [(&'static str, &'static str)])> {
    orbist_trace::skip!("Pure settings tab visibility check for developer builds");
    crate::pages::observe_shown(shell.sources()).then(|| {
        let tabs: &'static [(&str, &str)] = &[("Observe", "flask")];
        ("Developer", tabs)
    })
}

#[cfg(not(any(debug_assertions, feature = "alpha")))]
fn developer_group(_: &Shell) -> Option<(&'static str, &'static [(&'static str, &'static str)])> {
    orbist_trace::skip!("Developer group is excluded from normal release builds");
    None
}

fn navigation(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let chosen = shell.pages.tab.group();
    let extra = developer_group(shell);
    let groups = GROUPS.into_iter().chain(extra).map(|(name, tabs)| {
        let tabs = tabs
            .iter()
            .map(|(tab, glyph)| {
                let target = PLAIN_TABS
                    .iter()
                    .find(|(label, _)| label == tab)
                    .map_or(SettingsTab::General, |(_, target)| *target);
                let current = target == chosen;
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
                    .child(crate::locale::shown(tab))
                    .children((*tab == "Devices").then(|| dot(theme::ember(), 6.0)))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.run_setting(&Intent::Open(target), window, cx);
                    }))
            })
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .px(px(10.0))
                    .pb(px(6.0))
                    .child(heading(crate::locale::shown(name))),
            )
            .children(tabs)
    });
    div()
        .w(px(200.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(
            control("find-setting", Role::SearchInput, tr!("Find a setting, /"))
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
                .child(div().flex_1().child(tr!("Find a setting")))
                .child(keycap("/")),
        )
        .children(groups)
        .into_any_element()
}

fn switch(label: &str, on: bool) -> AnyElement {
    let state = if on { tr!("on") } else { tr!("off") };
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
    .border_color(if on { theme::accent() } else { theme::edge() })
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

fn button_intent(label: &str, action: &str) -> Option<Intent> {
    orbist_trace::skip!("Pure settings button mapping; run_setting traces the selected intent");
    if label == "Purge task data" || label == tr!("Purge task data") {
        Some(Intent::PromptPurge)
    } else if label == "Delete all local data" || label == tr!("Delete all local data") {
        Some(Intent::PromptReset)
    } else if action == tr!("Reset Orbist…") {
        Some(Intent::PromptRemoval(false))
    } else if action == tr!("Uninstall Orbist…") {
        Some(Intent::PromptRemoval(true))
    } else {
        None
    }
}

fn control_of(row: &SettingsRow, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Renders a settings row control; click handlers dispatch traced intents");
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
            let intent = button_intent(&row.label, action);
            let mut btn = button(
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
            .child(action.clone());
            if let Some(intent) = intent {
                btn = btn.on_click(cx.listener(move |shell, _, window, cx| {
                    shell.run_setting(&intent, window, cx);
                }));
            }
            vec![btn.into_any_element()]
        }
    }
}

fn setting(row: &SettingsRow, first: bool, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Renders a single settings row without mutating state");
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
    line.children(control_of(row, cx)).into_any_element()
}

fn permissions(shell: &Shell, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Draws the cached local policy and grant summaries");
    let view = shell.sources().permissions();
    let mut rows = Vec::new();
    if let Some((source, count)) = view.managed {
        let text = tr!(
            "Set by your organization · {source} · {count} settings",
            source = source,
            count = count
        );
        rows.push(
            control("organization", Role::Label, text.clone())
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(icon("building", 15.0, theme::quiet()))
                .child(text)
                .into_any_element(),
        );
    }
    for grant in view.grants {
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(tr!("Always"))
            .child(div().flex_1().child(grant.summary.clone()));
        if grant.ended {
            row = row.child(mono(tr!("Ended"), 12.0));
        } else {
            row = row.child(boards::outline(
                format!("{} {} {}", tr!("Revoke"), grant.summary, grant.id),
                tr!("Revoke"),
                Intent::RevokeAlways(grant.id),
                cx,
            ));
        }
        rows.push(row.into_any_element());
    }
    rows
}

const KEY_GROUPS: [(&str, &[Command]); 4] = [
    (
        "Talking",
        &[
            Command::Search,
            Command::MainMessage,
            Command::SwitchFirstMate,
        ],
    ),
    (
        "Cards",
        &[
            Command::Cards,
            Command::PreviousCard,
            Command::NextCard,
            Command::PutAside,
            Command::PutAllAside,
            Command::Maximize,
            Command::FindInCard,
            Command::PointAt,
            Command::Open,
        ],
    ),
    (
        "Tasks",
        &[
            Command::Board,
            Command::FindTask,
            Command::PreviousCrew,
            Command::NextCrew,
        ],
    ),
    (
        "Windows",
        &[
            Command::Settings,
            Command::ZoomIn,
            Command::ZoomOut,
            Command::ResetZoom,
            Command::Dismiss,
        ],
    ),
];

pub(super) fn command_icon(command: Command) -> &'static str {
    orbist_trace::skip!("Static icon lookup for shortcut rows");
    match command {
        Command::ZoomIn => "plus",
        Command::ZoomOut => "type",
        Command::ResetZoom => "reset",
        Command::Search | Command::FindTask => "search",
        Command::MainMessage => "msg",
        Command::SwitchFirstMate => "route",
        Command::Cards => "cards",
        Command::PreviousCard => "prev",
        Command::NextCard => "next",
        Command::NextCrew => "crew-next",
        Command::PutAside => "inbox",
        Command::PutAllAside => "layers",
        Command::Maximize => "max",
        Command::FindInCard => "scope",
        Command::PointAt => "pointer",
        Command::Open => "enter",
        Command::Board => "board",
        Command::PreviousCrew => "crew-prev",
        Command::Settings => "general",
        Command::Dismiss => "close",
    }
}

fn talk_row() -> gpui::Stateful<gpui::Div> {
    orbist_trace::skip!("Static keyboard help for local recording");
    let name = tr!("Talk to your first mate");
    let reason = tr!("Alt+M to record or accept, Alt+B to abandon");
    control("talk", Role::Label, format!("{name}: {reason}"))
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(34.0))
        .px(px(16.0))
        .child(icon("mic", 14.0, theme::quiet()))
        .child(
            div()
                .flex_1()
                .text_size(size_of(13.0))
                .text_color(theme::muted())
                .child(name),
        )
        .child(
            div()
                .text_size(size_of(12.0))
                .text_color(theme::quiet())
                .child(reason),
        )
}

fn key_actions(shell: &Shell, command: Command, cx: &mut Context<Shell>) -> gpui::Div {
    let act = |id: &'static str, name: &str| {
        button((id, command as usize), labelled(name, command.name()))
            .h(px(26.0))
            .px(px(10.0))
            .border_1()
            .border_color(theme::hairline_strong())
            .text_size(size_of(12.0))
    };
    orbist_trace::skip!("Render scope without recording shortcuts");
    let scope = if shell.keymap.keystroke(command).is_none() {
        tr!("unbound")
    } else if shell.keymap.while_typing(command) {
        tr!("Also while typing")
    } else {
        tr!("When not typing")
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .pl(px(42.0))
        .pr(px(16.0))
        .pb(px(10.0))
        .child(
            act("record", tr!("Record"))
                .border_color(theme::accent())
                .bg(theme::accent().opacity(0.1))
                .child(dot(theme::accent(), 5.0))
                .child(tr!("Record").to_owned())
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.recording = Some(command);
                    shell.root_focus.focus(window, cx);
                    cx.notify();
                })),
        )
        .child(
            act("remove", tr!("Remove"))
                .child(tr!("Remove").to_owned())
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.remove_key(command, window, cx);
                })),
        )
        .child(
            act("reset", tr!("Reset"))
                .child(tr!("Reset").to_owned())
                .on_click(cx.listener(move |shell, _, window, cx| {
                    let _collision_is_shown = shell.reset_key(command, window, cx);
                })),
        )
        .child(div().flex_1())
        .child(
            control(
                "where",
                Role::Label,
                tr!("Where it works: {scope}", scope = scope),
            )
            .text_size(size_of(12.0))
            .child(scope),
        )
}

fn key_row(shell: &Shell, command: Command, cx: &mut Context<Shell>) -> gpui::Div {
    orbist_trace::skip!("Render a shortcut row without exposing its binding");
    let chosen = shell.views.key_row == command;
    let cap = if shell.recording == Some(command) {
        tr!("press keys").to_owned()
    } else {
        shell.keymap.keycap(command)
    };
    let row = control(
        ("binding", command as usize),
        Role::Button,
        format!("{}: {cap}", command.name()),
    )
    .flex()
    .items_center()
    .gap(px(10.0))
    .h(px(34.0))
    .px(px(16.0))
    .cursor_pointer()
    .child(icon(command_icon(command), 14.0, theme::quiet()))
    .child(
        div()
            .flex_1()
            .text_size(size_of(13.0))
            .child(command.name()),
    )
    .children(
        shell
            .keymap
            .changed(command)
            .then(|| dot(theme::accent(), 5.0)),
    )
    .child(keycap(cap))
    .on_click(cx.listener(move |shell, _, _, cx| {
        shell.recording = None;
        shell.views.key_row = command;
        cx.notify();
    }));
    div()
        .flex()
        .flex_col()
        .child(row)
        .children(chosen.then(|| key_actions(shell, command, cx)))
}

fn key_tools() -> gpui::Div {
    let preset = |name: &str, current: bool| {
        control(
            gpui::SharedString::from(format!("preset-{name}")),
            Role::Label,
            tr!("Preset {name}", name = name),
        )
        .px(px(10.0))
        .h(px(24.0))
        .flex()
        .items_center()
        .rounded(px(6.0))
        .text_size(size_of(12.0))
        .bg(if current {
            theme::hover()
        } else {
            theme::clear()
        })
        .text_color(if current {
            theme::text()
        } else {
            theme::idle()
        })
        .child(name.to_owned())
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(16.0))
        .py(px(10.0))
        .child(heading(tr!("Preset")))
        .child(
            div()
                .flex()
                .gap(px(2.0))
                .p(px(2.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::hairline())
                .child(preset(tr!("Orbist"), true))
                .child(preset(tr!("Tmux"), false)),
        )
        .child(div().flex_1())
        .child(
            control("key-search", Role::SearchInput, tr!("Search keys"))
                .w(px(220.0))
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::hairline())
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(icon("search", 12.0, theme::quiet()))
                .child(
                    div()
                        .text_size(size_of(12.0))
                        .text_color(theme::quiet())
                        .child(tr!("Search keys")),
                ),
        )
}

fn keyboard(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Static platform availability and shortcut rows");
    let availability =
        tr!("Showing cards over other apps is unavailable. Shortcuts work only in Orbist.");
    let groups = KEY_GROUPS.map(|(name, commands)| {
        let shown = crate::locale::shown(name);
        let rows: Vec<_> = commands
            .iter()
            .map(|command| key_row(shell, *command, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme::hairline())
            .child(
                control(
                    gpui::SharedString::from(format!("keys-{name}")),
                    Role::Heading,
                    shown,
                )
                .px(px(16.0))
                .pt(px(10.0))
                .pb(px(4.0))
                .child(heading(shown)),
            )
            .children((name == KEY_GROUPS[0].0).then(talk_row))
            .children(rows)
    });
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(4.0))
                .child(heading(tr!("Keys")))
                .child(
                    control("scope", Role::Label, availability)
                        .text_size(size_of(12.0))
                        .text_color(theme::quiet())
                        .child(availability),
                ),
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
                .child(key_tools())
                .children(groups),
        )
        .into_any_element()
}

fn header(shell: &Shell, cx: &mut Context<Shell>) -> TitleBar {
    orbist_trace::skip!("Title bar displays the selected target");
    TitleBar::new().h(px(40.0)).pl(px(14.0)).child(
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                button("leave-settings", tr!("Back to the workspace"))
                    .p(px(4.0))
                    .child(icon("back", 14.0, theme::muted()))
                    .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx))),
            )
            .w_full()
            .child(div().flex_1())
            .children(super::device_scope::picker(shell, cx))
            .child(div().text_size(size_of(13.0)).child(tr!("Settings")))
            .child(
                button("close-settings", Command::Dismiss.accessible_label())
                    .p(px(4.0))
                    .child(keycap(Command::Dismiss.keycap()))
                    .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx))),
            ),
    )
}

#[allow(clippy::too_many_lines)]
fn destructive_confirmation(
    prompt: &crate::pages::DestructivePrompt,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Renders the inline destructive confirmation prompt");
    let (title, lead, scope, confirm_label, confirm_intent) = match prompt {
        crate::pages::DestructivePrompt::Purge { .. } => (
            tr!("Purge task data?"),
            tr!("Removes saved task records on this computer. Your project folders are kept."),
            "attempts",
            tr!("Confirm purge"),
            Intent::ConfirmPurge,
        ),
        crate::pages::DestructivePrompt::Removal(false) => (
            tr!("Reset Orbist?"),
            tr!("Orbist will quit. Projects, checkouts and provider logins are kept."),
            tr!("Local data, settings, traces, leases, Orbist credentials and autostart"),
            tr!("Confirm reset"),
            Intent::ConfirmRemoval(false),
        ),
        crate::pages::DestructivePrompt::Removal(true) => (
            tr!("Uninstall Orbist?"),
            tr!("Orbist will quit. Projects, checkouts and provider logins are kept."),
            tr!(
                "Local data, settings, traces, leases, Orbist credentials, autostart, app, launcher and icons. Remove managed packages separately."
            ),
            tr!("Confirm uninstall"),
            Intent::ConfirmRemoval(true),
        ),
        crate::pages::DestructivePrompt::Reset => (
            tr!("Delete all local data?"),
            tr!(
                "Removes saved tasks, settings and history on this computer. Your project folders are kept."
            ),
            "engine, attempts, requests, approvals, effects, checkpoints",
            tr!("Confirm delete"),
            Intent::ConfirmReset,
        ),
    };
    let scope_line = tr!("Scope: {scope}", scope = scope);
    let kept_line = tr!("Kept: your project folders");
    let mut panel = div()
        .p(px(16.0))
        .border_t_1()
        .border_color(theme::danger_edge())
        .bg(theme::raised())
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            control("destructive-title", Role::Heading, title)
                .text_size(size_of(14.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::lava())
                .child(title),
        )
        .child(
            control("destructive-lead", Role::Label, lead)
                .text_size(size_of(12.5))
                .text_color(theme::muted())
                .child(lead),
        )
        .child(
            control("destructive-scope", Role::Label, scope_line.clone())
                .text_size(size_of(12.5))
                .text_color(theme::text())
                .child(scope_line),
        )
        .child(
            control("destructive-kept", Role::Label, kept_line)
                .text_size(size_of(12.5))
                .text_color(theme::muted())
                .child(kept_line),
        );
    if let crate::pages::DestructivePrompt::Purge {
        preview: Some(count),
    } = prompt
    {
        let preview_line = tr!("Records to remove: {count}", count = count);
        panel = panel.child(
            control("destructive-preview", Role::Label, preview_line.clone())
                .text_size(size_of(12.5))
                .text_color(theme::text())
                .child(preview_line),
        );
    }
    panel
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(
                    button("destructive-confirm", confirm_label)
                        .h(px(30.0))
                        .px(px(14.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(theme::danger_edge())
                        .text_size(size_of(13.0))
                        .text_color(theme::lava())
                        .child(confirm_label)
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.run_setting(&confirm_intent, window, cx);
                        })),
                )
                .child(
                    button("destructive-cancel", tr!("Cancel"))
                        .h(px(30.0))
                        .px(px(14.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(theme::hairline_strong())
                        .text_size(size_of(13.0))
                        .text_color(theme::text())
                        .child(tr!("Cancel"))
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.run_setting(&Intent::CancelDestructive, window, cx);
                        })),
                ),
        )
        .into_any_element()
}

#[allow(clippy::zombie_processes)]
pub(super) fn remove_after_exit(uninstall: bool) -> std::io::Result<()> {
    use std::io::Write;
    use std::process::{ChildStdin, Command, Stdio};
    static CONFIRMATION: std::sync::OnceLock<ChildStdin> = std::sync::OnceLock::new();
    orbist_trace::event!("desktop.removal_confirmed", "uninstall": uninstall);
    let mut child = Command::new(std::env::current_exe()?)
        .arg(if uninstall { "uninstall" } else { "clean" })
        .stdin(Stdio::piped())
        .spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other(tr!("Missing confirmation pipe")))?;
    input.write_all(b"yes")?;
    CONFIRMATION
        .set(input)
        .map_err(|_| std::io::Error::other(tr!("Already quitting")))
}

fn live_start_over(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Composes the live Start over section with destructive confirmation rows");
    let rows = [
        SettingsRow {
            icon: "trash",
            label: tr!("Purge task data").to_owned(),
            hint: None,
            keycap: None,
            control: Control::Button {
                action: tr!("Purge").to_owned(),
                danger: true,
            },
        },
        SettingsRow {
            icon: "trash",
            label: tr!("Delete all local data").to_owned(),
            hint: None,
            keycap: None,
            control: Control::Button {
                action: tr!("Delete").to_owned(),
                danger: true,
            },
        },
        SettingsRow {
            icon: "trash",
            label: tr!("Reset this computer").to_owned(),
            hint: None,
            keycap: None,
            control: Control::Button {
                action: tr!("Reset Orbist…").to_owned(),
                danger: true,
            },
        },
        SettingsRow {
            icon: "trash",
            label: tr!("Remove the app").to_owned(),
            hint: None,
            keycap: None,
            control: Control::Button {
                action: tr!("Uninstall Orbist…").to_owned(),
                danger: true,
            },
        },
    ];
    let mut card = div()
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
        .children(
            rows.iter()
                .enumerate()
                .map(|(index, row)| setting(row, index == 0, cx)),
        );
    if let Some(prompt) = &shell.pages.destructive {
        card = card.child(destructive_confirmation(prompt, cx));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(div().pl(px(4.0)).child(heading(tr!("Start over"))))
        .child(card)
        .into_any_element()
}

fn general(shell: &Shell, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Composes General settings from current preferences");
    let mut rows = permissions(shell, cx);
    rows.push(shell.dictation.settings(cx));
    let sections = shell.workspace.general_settings().iter().map(|section| {
        if section.name == "Version" {
            return shell.update_settings(cx);
        }
        let mut card = div()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .children(
                section
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(index, row)| setting(row, index == 0, cx)),
            );
        if section.name == "Start over"
            && let Some(prompt) = &shell.pages.destructive
        {
            card = card.child(destructive_confirmation(prompt, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().pl(px(4.0)).child(heading(&section.name)))
            .child(card)
            .into_any_element()
    });
    rows.extend(sections);
    if shell.workspace.general_settings().is_empty() {
        rows.push(shell.update_settings(cx));
        rows.push(live_start_over(shell, cx));
    }
    rows
}

fn heading_of(head: Head, cx: &mut Context<Shell>) -> gpui::Div {
    let crumb = head.crumb;
    let back = head.back.map(|(name, intent)| {
        let line = boards::act(tr!("Back: {name}", name = name), intent, cx).justify_start();
        if crumb {
            return line
                .gap(px(10.0))
                .text_size(size_of(13.0))
                .text_color(theme::accent())
                .child(icon("chevron-left", 12.0, theme::accent()))
                .child(name)
                .child(keycap(Command::Dismiss.keycap()));
        }
        line.gap(px(6.0))
            .text_size(size_of(12.5))
            .text_color(theme::muted())
            .child(icon("back", 12.0, theme::quiet()))
            .child(name)
    });
    let actions = head.actions;
    let text = div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(back)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    control("settings-title", Role::Heading, tr!("Settings page"))
                        .text_size(size_of(28.0))
                        .child(head.title),
                )
                .children(head.beside),
        )
        .children((!head.lede.is_empty()).then(|| {
            div()
                .text_size(size_of(13.0))
                .text_color(theme::quiet())
                .child(head.lede)
        }));
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(text.flex_1().min_w_0())
        .children(actions)
}

pub fn view(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Settings render only reads current controls");
    let narrow = window.viewport_size().width < px(900.0);
    let drawn = if shell.remote_scope() {
        Some((
            Head::new(super::device_scope::title(shell.pages.tab), ""),
            Vec::new(),
        ))
    } else {
        boards::view(shell, &shell.pages, window, cx)
    };
    let (head, body) = drawn.unwrap_or_else(|| match () {
        () if shell.pages.tab == SettingsTab::Keyboard => (
            Head::new(
                tr!("Keyboard"),
                tr!("Pick a preset, then change any key. Click a row to edit it."),
            ),
            vec![keyboard(shell, cx)],
        ),
        () => (
            Head::new(
                tr!("General"),
                tr!("How Orbist starts, talks and keeps its files."),
            ),
            general(shell, cx),
        ),
    });
    let gap = match shell.pages.tab {
        SettingsTab::PersonalCloud | SettingsTab::DeviceHealth(_) => 16.0,
        _ => 28.0,
    };
    let content = div()
        .flex()
        .flex_col()
        .gap(px(gap))
        .map(|content| {
            if narrow {
                content.w_full().px(px(12.0))
            } else {
                content.w(px(760.0))
            }
        })
        .children(super::device_scope::banner(shell, cx))
        .child(heading_of(head, cx))
        .children(body);
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(header(shell, cx))
        .children(super::device_scope::menu(shell, cx))
        .children(shell.update_banner(cx))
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
                .children((!narrow).then(|| navigation(shell, cx)))
                .child(content),
        )
        .into_any_element()
}
