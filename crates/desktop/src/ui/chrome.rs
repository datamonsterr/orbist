use gpui::{
    AnyElement, Context, Div, FontWeight, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::TitleBar;
use gpui_component::status_bar::StatusBar;

use super::Shell;
use super::boards::{act, floating, item};
use super::common::mark;
use super::common::{button, control, dot, heading, icon, keycap, mono, size_of};
use super::stage::{self, state_color};
use super::top_bar::Menu;
use super::views;
use crate::cues::Cue;
use crate::keys::{Command, labelled};
use crate::model::{CrewState, Provider, pinned};
use crate::pages::Intent;
use crate::pages::SettingsTab;
use crate::session::{Overlay, Panel, Stage};
use crate::sources::Visibility;
use crate::theme;

fn tabs(shell: &Shell, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Render tab appearance from the current project snapshot");
    let switch = Command::SwitchFirstMate;
    shell
        .workspace
        .first_mates()
        .iter()
        .map(|mate| {
            let id = mate.id.clone();
            let active = shell.session.active() == mate.id;
            let (glyph, tint) = match mate.appearance {
                Some(pair) => super::common::project_mark(pair),
                None if active => ("pin", theme::accent()),
                None => ("pin", theme::quiet()),
            };
            button(
                gpui::SharedString::from(format!("tab-{}", mate.id)),
                labelled(&tr!("{a0} first mate", a0 = mate.name), &switch.keycap()),
            )
            .role(Role::Tab)
            .aria_selected(active)
            .h(px(28.0))
            .px(px(10.0))
            .text_size(size_of(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if mate.appearance.is_some() {
                tint
            } else if active {
                theme::text()
            } else {
                theme::quiet()
            })
            .bg(if active {
                theme::raised()
            } else {
                theme::clear()
            })
            .child(icon(glyph, 14.0, tint))
            .child(mate.name.clone())
            .on_click(cx.listener(move |shell, _, window, cx| shell.activate(&id, window, cx)))
            .into_any_element()
        })
        .collect()
}

fn open(
    overlay: Overlay,
    cx: &mut Context<Shell>,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static {
    cx.listener(move |shell: &mut Shell, _: &gpui::ClickEvent, window, cx| {
        shell.open_overlay(overlay.clone(), window, cx);
    })
}

fn workspace_badge(shell: &Shell, cx: &mut Context<Shell>) -> Option<gpui::Stateful<Div>> {
    orbist_trace::skip!("Render the workspace switch only when there are several workspaces");
    let sources = shell.workspace.sources();
    let workspaces = sources.workspaces();
    let active_workspace = sources.active_workspace();
    (workspaces.len() > 1).then(|| {
        button(
            "workspace-badge",
            tr!("Workspace: {a0}", a0 = active_workspace),
        )
        .h(px(28.0))
        .px(px(8.0))
        .text_size(size_of(12.0))
        .text_color(theme::muted())
        .border_1()
        .border_color(theme::hairline())
        .rounded(px(6.0))
        .child(active_workspace)
        .on_click(cx.listener(|shell, _, window, cx| {
            shell.open_overlay(Overlay::Settings, window, cx);
            shell.run_setting(&Intent::Open(SettingsTab::Projects), window, cx);
        }))
    })
}

pub fn title_bar(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Renders workspace badge, mate tabs, and toolbar buttons");
    let tool = |id: &'static str, label: String, glyph: &str| {
        button(id, label)
            .h(px(32.0))
            .min_w(px(32.0))
            .child(icon(glyph, 15.0, theme::muted()))
    };
    let tool_row = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(shell.toolbar.button(Menu::Motion, cx))
        .child(shell.toolbar.button(Menu::Keys, cx))
        .child(
            tool("search", Command::Search.accessible_label(), "search")
                .px(px(8.0))
                .child(keycap(Command::Search.keycap()))
                .on_click(open(Overlay::Search, cx)),
        )
        .child(
            tool(
                "board",
                labelled(Command::Board.name(), &shell.keymap.keycap(Command::Board)),
                "board",
            )
            .px(px(8.0))
            .child(keycap(shell.keymap.keycap(Command::Board)))
            .on_click(cx.listener(|shell, _, window, cx| {
                shell.show_stage(Stage::Board, window, cx);
            })),
        )
        .child({
            let count = shell.cards().len();
            tool("cards", Command::Cards.accessible_label(), "doc")
                .px(px(8.0))
                .children((count > 0).then(|| {
                    control(
                        "cards-count",
                        Role::Label,
                        tr!("{a0} cards", a0 = count).to_owned(),
                    )
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(999.0))
                    .bg(theme::accent().opacity(0.18))
                    .child(mono(count.to_string(), 10.5).text_color(theme::accent()))
                }))
                .child(keycap(Command::Cards.keycap()))
                .on_click(open(Overlay::Cards, cx))
        })
        .child(
            tool("settings", Command::Settings.accessible_label(), "sliders")
                .px(px(8.0))
                .child(keycap(Command::Settings.keycap()))
                .on_click(open(Overlay::Settings, cx)),
        );
    TitleBar::new()
        .h(px(40.0))
        .pl(px(14.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon("brand", 20.0, theme::accent()))
                .children(workspace_badge(shell, cx))
                .children(tabs(shell, cx))
                .child(shell.toolbar.button(Menu::Mates, cx))
                .child(
                    tool("add-project", tr!("Add project").to_owned(), "plus").on_click(
                        cx.listener(|shell, _, window, cx| shell.add_project(window, cx)),
                    ),
                )
                .child(
                    control(
                        "switch-hint",
                        Role::Group,
                        Command::SwitchFirstMate.accessible_label(),
                    )
                    .child(keycap(Command::SwitchFirstMate.keycap())),
                ),
        )
        .child(tool_row.pr(px(8.0)))
        .into_any_element()
}

fn left_rail(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let current = shell.session.panel();
    let stage = shell.session.stage().clone();
    let entries = shell.sources().panel_entries();
    let buttons = |bottom: bool, cx: &mut Context<Shell>| {
        entries
            .iter()
            .filter(|panel| !panel.right && panel.bottom == bottom)
            .filter(|panel| panel.visibility != Visibility::Hidden)
            .filter_map(|panel| rail_button(&panel.name, current, &stage, cx))
            .collect::<Vec<_>>()
    };
    let top = buttons(false, cx);
    let bottom = buttons(true, cx);
    div()
        .w(px(52.0))
        .h_full()
        .flex_none()
        .border_r_1()
        .border_color(theme::hairline())
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .py(px(12.0))
        .children(top)
        .child(div().flex_1())
        .children(bottom)
        .into_any_element()
}

fn rail_button(
    name: &str,
    current: Option<Panel>,
    stage: &Stage,
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    orbist_trace::skip!("Rail shortcuts delegate panel changes to toggle_panel");
    let (id, label, panel) = match name {
        "Batches" => ("batch", tr!("Batches"), Some(Panel::Batches)),
        "Activity" => ("activity", tr!("Activity"), Some(Panel::Activity)),
        "Tasks" => ("crew", tr!("Crew"), Some(Panel::Tasks)),
        "Knowledge" => ("knowledge", tr!("Knowledge"), None),
        _ => return None,
    };
    let chosen = match panel {
        Some(Panel::Tasks) => current == panel || (current.is_none() && *stage == Stage::Orbit),
        Some(_) => current == panel,
        None => *stage == Stage::Knowledge,
    };
    Some(
        button(id, label)
            .size(px(32.0))
            .bg(if chosen {
                theme::raised()
            } else {
                theme::clear()
            })
            .child(icon(
                id,
                16.0,
                if chosen {
                    theme::text()
                } else {
                    theme::muted()
                },
            ))
            .on_click(cx.listener(move |shell, _, window, cx| match panel {
                Some(panel) => shell.toggle_panel(panel, cx),
                None => shell.show_stage(Stage::Knowledge, window, cx),
            }))
            .into_any_element(),
    )
}

fn right_rail(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Pure right rail rendering of crew grouped by state");
    let crew = shell
        .workspace
        .first_mate(shell.session.active())
        .map_or_else(Vec::new, |mate| mate.crew.clone());
    let groups = [
        (CrewState::Asking, tr!("Asking you")),
        (CrewState::Failed, tr!("Failed")),
        (CrewState::Working, tr!("Working")),
        (CrewState::Queued, tr!("Queued")),
        (CrewState::Blocked, tr!("Blocked")),
        (CrewState::Landed, tr!("Landed")),
    ];
    let mut rail = div()
        .w(px(56.0))
        .h_full()
        .flex_none()
        .border_l_1()
        .border_color(theme::hairline())
        .flex()
        .flex_col()
        .items_center()
        .gap(px(14.0))
        .pt(px(14.0));
    let offered = shell.sources().panel_visibility(tr!("Crew")) != Visibility::Hidden;
    for (state, label) in groups.into_iter().filter(|_| offered) {
        let members: Vec<_> = crew.iter().filter(|crew| crew.state == state).collect();
        if members.is_empty() {
            continue;
        }
        let color = if state == CrewState::Landed {
            theme::muted()
        } else {
            state_color(state)
        };
        let count = members.len();
        let marks = members.into_iter().map(|member| {
            let key = member.key.clone();
            button(
                gpui::SharedString::from(format!("rail-{}", member.key)),
                format!("{label}: {}", member.accessible_label()),
            )
            .size(px(28.0))
            .child(
                gpui::svg()
                    .path(member.provider.mark_path())
                    .size(px(16.0))
                    .text_color(color),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.session.focus_crew(&key);
                shell.sync_focus(window, cx);
            }))
        });
        rail = rail.child(
            div()
                .w(px(36.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(7.0))
                .pb(px(14.0))
                .border_b_1()
                .border_color(theme::hairline_faint())
                .child(
                    control(
                        gpui::SharedString::from(format!("count-{label}")),
                        Role::Label,
                        format!("{label}: {count}"),
                    )
                    .child(mark(Cue::crew(state), color, 8.0)),
                )
                .children(marks),
        );
    }
    if let Some(entry) = shell.sources().panel_entries().iter().find(|entry| {
        entry.name == "Batches" && entry.right && entry.visibility != Visibility::Hidden
    }) {
        if entry.bottom {
            rail = rail.child(div().flex_1());
        }
        rail = rail.children(rail_button(
            "Batches",
            shell.session.panel(),
            shell.session.stage(),
            cx,
        ));
    }
    rail.into_any_element()
}

const fn system_login(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Claude => Some("system-claude"),
        Provider::Codex => Some("system-codex"),
        _ => None,
    }
}

fn account_menu(shell: &Shell, provider: Provider, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let name = format!("meter-{}", provider.name());
    if shell.pages.menu.as_deref() != Some(name.as_str()) {
        return None;
    }
    let mode = shell.workspace.login_mode(shell.session.active());
    let choice = |label: &str, text: String, chosen: String, account, cx: &mut Context<Shell>| {
        let glyph = if chosen == mode { "check" } else { "dots" };
        let intent = Intent::Login {
            mode: chosen,
            account,
        };
        item(label.to_owned(), glyph, text, intent, cx).into_any_element()
    };
    let auto = tr!("Auto");
    let mut choices = vec![choice(auto, auto.to_owned(), "Auto".to_owned(), None, cx)];
    for account in shell.sources().intelligence().accounts {
        if account.provider == provider.name() {
            choices.push(choice(
                &tr!("Use {account}", account = account.id()),
                account.name.clone(),
                pinned(&account.name),
                Some(account.id()),
                cx,
            ));
        }
    }
    if let Some(system) = system_login(provider) {
        choices.push(choice(
            tr!("Use the system login"),
            tr!("System login").to_owned(),
            pinned(system),
            None,
            cx,
        ));
    }
    Some(floating(true, choices))
}

pub fn status_bar(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let branch = shell
        .workspace
        .first_mate(shell.session.active())
        .and_then(|mate| mate.branch.clone());
    let meter = |provider: Provider, used: Option<u8>, cx: &mut Context<Shell>| {
        let label = match used {
            Some(used) => tr!("{a0} quota {used}% used", a0 = provider.name(), used = used),
            None => tr!("{a0} quota unknown", a0 = provider.name()),
        };
        let used = used.unwrap_or_default();
        let color = if used >= 80 {
            theme::ember()
        } else {
            theme::accent()
        };
        let button = act(
            label,
            Intent::Menu(format!("meter-{}", provider.name())),
            cx,
        )
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            gpui::svg()
                .path(provider.mark_path())
                .size(px(12.0))
                .text_color(theme::muted()),
        )
        .child(
            div()
                .w(px(40.0))
                .h(px(3.0))
                .rounded(px(2.0))
                .bg(theme::hover())
                .child(
                    div()
                        .h(px(3.0))
                        .rounded(px(2.0))
                        .w(px(0.4 * f32::from(used)))
                        .bg(color),
                ),
        );
        div()
            .relative()
            .flex_none()
            .child(button)
            .children(account_menu(shell, provider, cx))
    };
    let mut left = div().flex().items_center().gap(px(16.0));
    if let Some(branch) = branch {
        left = left.child(
            control(
                "branch",
                Role::Label,
                tr!("Branch {branch}", branch = branch),
            )
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(icon("branch", 12.0, theme::quiet()))
            .child(mono(branch, 11.0)),
        );
    }
    left = left.child(
        control(
            "computer",
            Role::Label,
            tr!("Computer {a0}", a0 = shell.workspace.computer()),
        )
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(dot(theme::accent(), 6.0))
        .child(mono(shell.workspace.computer().to_owned(), 11.0)),
    );
    let right = div().flex().items_center().gap(px(16.0)).children(
        shell
            .workspace
            .quotas()
            .iter()
            .map(|quota| meter(quota.provider, quota.used_percent, cx))
            .collect::<Vec<_>>(),
    );
    StatusBar::new()
        .left(left)
        .right(right)
        .h(px(28.0))
        .px(px(14.0))
        .bg(theme::void())
        .border_color(theme::hairline())
        .text_color(theme::quiet())
        .into_any_element()
}

fn center(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    if let Some(stage) = views::stage(shell, cx) {
        return div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(stage)
            .into_any_element();
    }
    let body = if shell.quiet() {
        views::greeting(shell, cx)
    } else {
        stage::view(shell, cx)
    };
    if shell.session.panel().is_none() {
        return body;
    }
    let caption = tr!("Rows on both rails wear the same marks as the orbit");
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .child(div().flex_1().min_h_0().flex().child(body))
        .child(
            control("orbit-caption", Role::Label, caption)
                .flex()
                .justify_center()
                .pb(px(14.0))
                .child(heading(caption)),
        )
        .into_any_element()
}

fn column() -> Div {
    div()
        .w(px(300.0))
        .flex_none()
        .h_full()
        .p(px(10.0))
        .flex()
        .flex_col()
        .justify_end()
        .gap(px(10.0))
        .border_color(theme::hairline())
}

fn offers(shell: &Shell, name: &str) -> bool {
    shell.sources().panel_visibility(name) != Visibility::Hidden
}

fn create_panel_slot(cx: &mut Context<Shell>) -> AnyElement {
    let ask = button("create-panel", tr!("Create your own panel"))
        .justify_start()
        .gap(px(8.0))
        .child(icon("plus", 14.0, theme::accent()))
        .child(
            div()
                .text_size(size_of(13.0))
                .child(tr!("Create your own panel")),
        )
        .on_click(cx.listener(|shell, _, window, cx| {
            shell.start_with(tr!("Create a panel that shows "), window, cx);
        }));
    let hide = button("hide-create-panel", tr!("Hide the new panel slot"))
        .text_size(size_of(12.0))
        .text_color(theme::quiet())
        .child(tr!("Hide"))
        .on_click(cx.listener(|shell, _, _, cx| {
            shell.views.no_panel_slot = true;
            cx.notify();
        }));
    div()
        .p(px(14.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .rounded(px(14.0))
        .border_1()
        .border_dashed()
        .border_color(theme::hairline_strong())
        .child(div().flex().justify_between().child(ask).child(hide))
        .child(
            div()
                .text_size(size_of(12.0))
                .text_color(theme::quiet())
                .child(tr!("Tell your first mate what this should show")),
        )
        .into_any_element()
}

fn headed(id: &'static str, glyph: &str, title: &str, count: Option<usize>) -> gpui::Stateful<Div> {
    button(id, title.to_owned())
        .h(px(44.0))
        .px(px(12.0))
        .gap(px(8.0))
        .justify_start()
        .rounded(px(14.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
        .child(icon("chevron", 10.0, theme::quiet()))
        .child(icon(glyph, 13.0, theme::muted()))
        .child(div().flex_1().child(heading(title)))
        .children(count.map(|count| mono(count.to_string(), 11.0)))
}

fn batches(shell: &Shell, right: bool, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Render delivery panel on its configured rail");
    let panel = shell.sources().panel_entries().into_iter().find(|entry| {
        entry.name == "Batches" && entry.right == right && entry.visibility != Visibility::Hidden
    })?;
    if shell.session.panel() == Some(Panel::Batches) || panel.visibility == Visibility::Shown {
        return Some(views::panel(shell, Panel::Batches, cx).into_any_element());
    }
    let count = shell.sources().batches().len();
    Some(
        headed("open-batches", "batch", tr!("Batches"), Some(count))
            .on_click(cx.listener(|shell, _, _, cx| shell.toggle_panel(Panel::Batches, cx)))
            .into_any_element(),
    )
}

fn docked_left(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Compose left dock from panel preferences");
    let slot = (!shell.views.no_panel_slot).then(|| create_panel_slot(cx));
    let activity = offers(shell, "Activity").then(|| views::panel(shell, Panel::Activity, cx));
    column()
        .border_r_1()
        .children(slot)
        .children(activity)
        .children(batches(shell, false, cx))
        .into_any_element()
}

fn docked_right(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Compose right dock from panel preferences");
    let tasks = offers(shell, "Tasks").then(|| views::panel(shell, Panel::Tasks, cx));
    let knowledge = offers(shell, "Knowledge").then(|| {
        let items = views::crew(shell).len() + 1;
        headed("open-knowledge", "knowledge", tr!("Knowledge"), None)
            .child(icon("arrow-up-right", 11.0, theme::muted()))
            .child(mono(items.to_string(), 11.0))
            .on_click(cx.listener(|shell, _, window, cx| {
                shell.show_stage(Stage::Knowledge, window, cx);
            }))
    });
    let rules = shell.sources().rules();
    let paused = rules.iter().filter(|rule| rule.paused).count();
    let marks = [("refresh", rules.len() - paused), ("pause", paused)]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(glyph, count)| {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon(glyph, 11.0, theme::muted()))
                .child(mono(count.to_string(), 11.0))
        });
    let automation = headed("open-automation", "automation", tr!("Automation"), None)
        .children(marks)
        .on_click(cx.listener(|shell, _, window, cx| {
            shell.show_settings(SettingsTab::Automation, window, cx);
        }));
    column()
        .border_l_1()
        .children(tasks)
        .children(knowledge)
        .children(offers(shell, "Automation").then_some(automation))
        .children(batches(shell, true, cx))
        .into_any_element()
}

pub fn main_view(shell: &Shell, _: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("The main view only renders current workspace and release state");
    let docked = shell.session.panel().is_some();
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(title_bar(shell, cx))
        .children(shell.update_banner(cx))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(if docked {
                    docked_left(shell, cx)
                } else {
                    left_rail(shell, cx)
                })
                .child(center(shell, cx))
                .child(if docked {
                    docked_right(shell, cx)
                } else {
                    right_rail(shell, cx)
                }),
        )
        .child(status_bar(shell, cx))
        .into_any_element()
}

#[cfg(test)]
mod project_tests {
    use super::*;
    #[gpui::test]
    fn project_tab_and_center_share_the_selected_mark(cx: &mut gpui::TestAppContext) {
        use crate::{
            fixture::FixtureWorkspace,
            ui::{self, Motion},
        };
        cx.update(ui::init);
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(
                std::rc::Rc::new(FixtureWorkspace::managed()),
                Motion::Frozen(0.),
                window,
                cx,
            )
        });
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                for (id, glyph) in [("orbist", "folder"), ("fieldnotes", "bolt")] {
                    shell.activate(id, window, cx);
                    let mate = shell.workspace.first_mate(shell.session.active()).unwrap();
                    let (icon, tint) = ui::common::project_mark(mate.appearance.unwrap());
                    assert_eq!(icon, glyph);
                    assert_ne!(tint, theme::quiet());
                    assert_eq!(tabs(shell, cx).len(), shell.workspace.first_mates().len());
                    drop(stage::view(shell, cx));
                }
            });
        });
    }
}
