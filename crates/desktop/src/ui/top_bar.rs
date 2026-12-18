use super::{
    Shell,
    common::{button, control, heading, icon, size_of},
};
use crate::{
    keys::Command,
    pages::{Flag, Intent, SettingsTab},
    theme,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Role, ScrollHandle, StatefulInteractiveElement, Styled, Window, div, px,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Menu {
    Mates,
    Motion,
    Keys,
}
const MENUS: [Menu; 3] = [Menu::Mates, Menu::Motion, Menu::Keys];

enum Choice {
    Mate(String),
    Add,
    Manage,
    Reduce,
    Keyboard,
}

pub(super) struct Toolbar {
    buttons: [FocusHandle; 3],
    open: Option<Menu>,
    rows: Vec<(FocusHandle, String, Choice)>,
    scroll: ScrollHandle,
    pub(super) system_reduced: bool,
}

impl Toolbar {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        orbist_trace::skip!("Initialize local toolbar focus and system motion preference");
        Self {
            buttons: MENUS.map(|_| cx.focus_handle()),
            open: None,
            rows: Vec::new(),
            scroll: ScrollHandle::new(),
            system_reduced: cx.reduce_motion(),
        }
    }

    pub(super) fn button(&self, menu: Menu, cx: &mut Context<Shell>) -> AnyElement {
        orbist_trace::skip!("Render a labelled popover trigger");
        let (id, label, glyph) = match menu {
            Menu::Mates => ("mates", tr!("First mate switcher"), "chevron-down"),
            Menu::Motion => ("motion", tr!("Motion controls"), "bars"),
            Menu::Keys => ("keys", tr!("Keyboard shortcuts"), "keyboard"),
        };
        button(id, label)
            .track_focus(&self.buttons[menu as usize])
            .aria_expanded(self.open == Some(menu))
            .aria_keyshortcuts("F6")
            .h(px(32.))
            .min_w(px(32.))
            .focus(|s| {
                s.bg(theme::hover())
                    .border_1()
                    .border_color(theme::accent())
            })
            .child(icon(glyph, 16., theme::muted()))
            .on_click(cx.listener(move |shell, _, window, cx| shell.open_toolbar(menu, window, cx)))
            .into_any_element()
    }
}

impl Shell {
    pub(crate) fn open_toolbar(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::skip!("Open a local navigation menu without recording project names");
        let bar = &mut self.toolbar;
        bar.open = Some(menu);
        bar.scroll = ScrollHandle::new();
        bar.rows.clear();
        let mut push = |label: String, action| bar.rows.push((cx.focus_handle(), label, action));
        match menu {
            Menu::Mates => {
                for mate in self.workspace.first_mates() {
                    push(
                        tr!("{a0} first mate", a0 = mate.name),
                        Choice::Mate(mate.id.clone()),
                    );
                }
                push(tr!("Add another first mate").to_owned(), Choice::Add);
                push(tr!("Manage first mates").to_owned(), Choice::Manage);
            }
            Menu::Motion => {
                let label = if self.workspace.sources().appearance().reduced_motion {
                    tr!("Follow system motion")
                } else {
                    tr!("Always reduce motion")
                };
                push(label.to_owned(), Choice::Reduce);
            }
            Menu::Keys => push(tr!("All keyboard shortcuts").to_owned(), Choice::Keyboard),
        }
        bar.rows[0].0.focus(window, cx);
        cx.notify();
    }

    fn close_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::skip!("Restore keyboard focus to the opening button");
        if let Some(menu) = self.toolbar.open.take() {
            self.toolbar.buttons[menu as usize].focus(window, cx);
            cx.notify();
        }
    }

    fn choose_toolbar(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::skip!(
            "Delegate menu selection to existing navigation and preference actions"
        );
        self.close_toolbar(window, cx);
        match &self.toolbar.rows[index].2 {
            Choice::Mate(id) => self.activate(&id.clone(), window, cx),
            Choice::Manage => self.show_settings(SettingsTab::Projects, window, cx),
            Choice::Add => self.add_project(window, cx),
            Choice::Keyboard => self.show_settings(SettingsTab::Keyboard, window, cx),
            Choice::Reduce => self.run_setting(&Intent::Toggle(Flag::ReducedMotion), window, cx),
        }
    }

    pub(super) fn add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::skip!("Focus the existing project registration form");
        self.show_settings(SettingsTab::Projects, window, cx);
        self.run_setting(
            &Intent::Menu(super::boards::projects::FOLDER_FORM.to_owned()),
            window,
            cx,
        );
        self.new_folder.focus_handle(cx).focus(window, cx);
    }

    pub(super) fn toolbar_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        orbist_trace::skip!("Toolbar keyboard navigation never records input");
        if self.session.overlay().is_some()
            || self.session.in_first_run()
            || self.workspace.store_recovery().is_some()
        {
            return;
        }
        let key = super::spelled(&event.keystroke);
        let bar = &self.toolbar;
        if bar.open.is_some() {
            let i = bar
                .rows
                .iter()
                .position(|r| r.0.is_focused(window))
                .unwrap_or_default();
            let n = bar.rows.len();
            match key.as_str() {
                "escape" | "f6" => self.close_toolbar(window, cx),
                "enter" | "space" => self.choose_toolbar(i, window, cx),
                "down" | "tab" | "up" | "shift-tab" => {
                    let next = if matches!(key.as_str(), "up" | "shift-tab") {
                        (i + n - 1) % n
                    } else {
                        (i + 1) % n
                    };
                    bar.rows[next].0.focus(window, cx);
                    bar.scroll.scroll_to_item(next);
                }
                _ => {}
            }
        } else if let Some(i) = bar.buttons.iter().position(|b| b.is_focused(window)) {
            match key.as_str() {
                "escape" => self.sync_focus(window, cx),
                "enter" | "space" | "down" => self.open_toolbar(MENUS[i], window, cx),
                "tab" | "right" | "f6" => bar.buttons[(i + 1) % 3].focus(window, cx),
                "shift-tab" | "left" => bar.buttons[(i + 2) % 3].focus(window, cx),
                _ => return,
            }
        } else if key == "f6" {
            bar.buttons[0].focus(window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    fn toolbar_rows(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        orbist_trace::skip!("Render focusable choices for the open menu");
        div()
            .id("toolbar-rows")
            .max_h(px(300.))
            .overflow_y_scroll()
            .track_scroll(&self.toolbar.scroll)
            .children(
                self.toolbar
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(i, (focus, label, action))| {
                        let active =
                            matches!(action, Choice::Mate(id) if id == self.session.active());
                        button(("toolbar-item", i), label.clone())
                            .track_focus(focus)
                            .aria_selected(active)
                            .w_full()
                            .h(px(34.))
                            .px(px(8.))
                            .justify_start()
                            .focus(|s| {
                                s.bg(theme::hover())
                                    .border_1()
                                    .border_color(theme::accent())
                            })
                            .when(active, |b| b.child(icon("check", 14., theme::accent())))
                            .child(label.clone())
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.choose_toolbar(i, window, cx);
                            }))
                    }),
            )
    }

    pub(super) fn toolbar_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        orbist_trace::skip!("Render keyboard and screen reader controls from current preferences");
        let bar = &self.toolbar;
        let menu = bar.open?;
        let title = match menu {
            Menu::Mates => tr!("First mate switcher"),
            Menu::Motion => tr!("Motion controls"),
            Menu::Keys => tr!("Keyboard shortcuts"),
        };
        let mut panel = control("toolbar-popup", Role::Dialog, title)
            .absolute()
            .top(px(44.))
            .w(px(312.))
            .when(menu == Menu::Mates, |s| s.left(px(44.)))
            .when(menu != Menu::Mates, |s| s.right(px(12.)))
            .flex()
            .flex_col()
            .p(px(12.))
            .gap(px(6.))
            .rounded(px(12.))
            .bg(theme::raised())
            .shadow_lg()
            .border_1()
            .border_color(theme::hairline())
            .text_size(size_of(13.))
            .child(heading(title));
        if menu == Menu::Motion {
            let system = if bar.system_reduced {
                tr!("System motion: reduced")
            } else {
                tr!("System motion: full")
            };
            let current = if cx.reduce_motion() {
                tr!("Orbist motion: reduced")
            } else {
                tr!("Orbist motion: full")
            };
            panel = panel
                .child(control("motion-system", Role::Label, system).child(system))
                .child(control("motion-current", Role::Label, current).child(current));
        }
        if menu == Menu::Keys {
            for command in [
                Command::SwitchFirstMate,
                Command::Search,
                Command::Cards,
                Command::Board,
                Command::Settings,
                Command::Dismiss,
            ] {
                panel = panel.child(
                    div()
                        .flex()
                        .justify_between()
                        .child(command.name())
                        .child(super::common::keycap(self.keymap.keycap(command))),
                );
            }
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .child(div().absolute().inset_0().on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.close_toolbar(window, cx)),
                ))
                .child(panel.occlude().child(self.toolbar_rows(cx)))
                .into_any_element(),
        )
    }
}
