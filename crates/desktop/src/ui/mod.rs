mod cards;
mod chrome;
mod common;
mod draw;
mod first_run;
mod search_panel;
mod settings_page;
mod stage;

use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyBinding, ModifiersChangedEvent, ParentElement, Render, ScrollHandle, Styled, Subscription,
    Window, actions, div,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Theme, ThemeMode};

use crate::keys::Command;
use crate::model::Workspace;
use crate::search::{SearchEntry, search};
use crate::session::{Focus, Overlay, Session};
use crate::theme;

actions!(
    orbist,
    [
        OpenSearch,
        OpenCards,
        OpenSettings,
        SwitchFirstMate,
        PreviousCrew,
        NextCrew,
        Open,
        Dismiss,
        PreviousItem,
        NextItem,
        PreviousChoice,
        NextChoice,
    ]
);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Live,
    Frozen(f32),
}

const ROOT: &str = "Orbist";
const IN_INPUT: &str = "Orbist > Input";

fn bindings() -> Vec<KeyBinding> {
    let mut bindings = Vec::new();
    for context in [ROOT, IN_INPUT] {
        bindings.extend([
            KeyBinding::new(Command::Search.keystroke(), OpenSearch, Some(context)),
            KeyBinding::new(Command::Cards.keystroke(), OpenCards, Some(context)),
            KeyBinding::new(Command::Settings.keystroke(), OpenSettings, Some(context)),
            KeyBinding::new(
                Command::SwitchFirstMate.keystroke(),
                SwitchFirstMate,
                Some(context),
            ),
            KeyBinding::new(
                Command::PreviousCrew.keystroke(),
                PreviousCrew,
                Some(context),
            ),
            KeyBinding::new(Command::NextCrew.keystroke(), NextCrew, Some(context)),
            KeyBinding::new(Command::Dismiss.keystroke(), Dismiss, Some(context)),
        ]);
    }
    bindings.extend([
        KeyBinding::new(Command::Open.keystroke(), Open, Some(ROOT)),
        KeyBinding::new("left", PreviousItem, Some(ROOT)),
        KeyBinding::new("right", NextItem, Some(ROOT)),
        KeyBinding::new("up", PreviousChoice, Some(IN_INPUT)),
        KeyBinding::new("down", NextChoice, Some(IN_INPUT)),
    ]);
    bindings
}

pub fn init(cx: &mut App) {
    gpui_component::init(cx);
    Theme::change(ThemeMode::Dark, None, cx);
    let shared = Theme::global_mut(cx);
    shared.font_family = theme::SANS.into();
    shared.mono_font_family = theme::MONO.into();
    shared.colors.background = theme::void();
    shared.colors.foreground = theme::text();
    shared.colors.muted_foreground = theme::quiet();
    shared.colors.caret = theme::accent();
    shared.colors.ring = theme::accent_glow();
    shared.colors.title_bar = theme::void();
    shared.colors.title_bar_border = theme::hairline();
    shared.colors.selection = theme::accent_fill();
    cx.bind_keys(bindings());
}

pub struct Shell {
    workspace: Rc<dyn Workspace>,
    session: Session,
    motion: Motion,
    composer: Entity<InputState>,
    query: Entity<InputState>,
    root_focus: FocusHandle,
    selected_result: usize,
    results_scroll: ScrollHandle,
    card_index: usize,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(
        workspace: Rc<dyn Workspace>,
        motion: Motion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("give your first mate a task, or hold right ⌥ to talk")
        });
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search commands, cards and settings")
        });
        let subscriptions = vec![
            cx.subscribe_in(&composer, window, |shell, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    shell.session.set_draft(state.read(cx).value().to_string());
                }
                if matches!(event, InputEvent::Focus) {
                    shell.session.focus_composer();
                    cx.notify();
                }
            }),
            cx.subscribe_in(&query, window, |shell, _, event, window, cx| match event {
                InputEvent::Change => {
                    shell.selected_result = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => shell.run_selected(window, cx),
                InputEvent::Focus | InputEvent::Blur => {}
            }),
        ];
        let session = Session::new(workspace.as_ref());
        Self {
            workspace,
            session,
            motion,
            composer,
            query,
            root_focus: cx.focus_handle(),
            selected_result: 0,
            results_scroll: ScrollHandle::new(),
            card_index: 0,
            _subscriptions: subscriptions,
        }
    }

    #[must_use]
    pub fn session(&self) -> &Session {
        &self.session
    }

    #[must_use]
    pub fn composer_text(&self, cx: &App) -> String {
        self.composer.read(cx).value().to_string()
    }

    #[must_use]
    pub fn composer_is_focused(&self, window: &Window, cx: &App) -> bool {
        self.composer.focus_handle(cx).is_focused(window)
    }

    pub fn open_overlay(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.in_first_run() {
            return;
        }
        match &overlay {
            Overlay::Search => {
                self.selected_result = 0;
                self.query
                    .update(cx, |query, cx| query.set_value("", window, cx));
            }
            Overlay::Cards => self.card_index = 0,
            Overlay::Settings | Overlay::TaskDetail(_) => {}
        }
        self.session.open(overlay);
        self.sync_focus(window, cx);
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session.dismiss();
        self.sync_focus(window, cx);
    }

    pub fn activate(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.session.activate(id);
        self.show_first_mate(window, cx);
    }

    pub fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.in_first_run() {
            self.root_focus.focus(window, cx);
        } else {
            match (self.session.focus(), self.session.overlay()) {
                (Focus::Composer, _) => self.composer.focus_handle(cx).focus(window, cx),
                (_, Some(Overlay::Search)) => self.query.focus_handle(cx).focus(window, cx),
                _ => self.root_focus.focus(window, cx),
            }
        }
        cx.notify();
    }

    fn show_first_mate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.session.draft().to_owned();
        self.composer
            .update(cx, |composer, cx| composer.set_value(draft, window, cx));
        self.sync_focus(window, cx);
    }

    fn results(&self, cx: &App) -> Vec<SearchEntry> {
        self.groups(cx)
            .into_iter()
            .flat_map(|group| group.entries)
            .collect()
    }

    fn groups(&self, cx: &App) -> Vec<crate::search::SearchGroup> {
        search(
            self.workspace.as_ref(),
            self.session.active(),
            &self.query.read(cx).value(),
        )
    }

    fn run_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.results(cx).into_iter().nth(self.selected_result) else {
            return;
        };
        self.run_entry(&entry, window, cx);
    }

    fn run_entry(&mut self, entry: &SearchEntry, window: &mut Window, cx: &mut Context<Self>) {
        if entry.refused.is_some() {
            return;
        }
        if entry.title == Command::Cards.name() {
            self.open_overlay(Overlay::Cards, window, cx);
        } else if entry.title == Command::Settings.name() || entry.detail == "General" {
            self.open_overlay(Overlay::Settings, window, cx);
        } else if entry.title == Command::SwitchFirstMate.name() {
            self.dismiss(window, cx);
            self.session.switch_recent();
            self.session.end_switch();
            self.show_first_mate(window, cx);
        } else if !entry.detail.is_empty() {
            self.open_overlay(Overlay::TaskDetail(entry.detail.clone()), window, cx);
        }
    }

    fn select_crew(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.overlay().is_some() || self.session.in_first_run() {
            return;
        }
        self.session.select_crew(self.workspace.as_ref(), delta);
        self.sync_focus(window, cx);
    }

    fn open_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.in_first_run() {
            self.session.finish_first_run();
        } else if self.session.overlay() == Some(&Overlay::Cards) {
            let key = self
                .workspace
                .cards(self.session.active())
                .get(self.card_index)
                .map(|card| card.key.clone());
            if let Some(key) = key {
                self.session.open(Overlay::TaskDetail(key));
            }
        } else if self.session.overlay().is_none() {
            self.session.open_selected_detail();
        }
        self.sync_focus(window, cx);
    }

    fn move_item(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.session.in_first_run() {
            self.session.move_first_run_choice(delta);
        } else if self.session.overlay() == Some(&Overlay::Cards) {
            let length = self.workspace.cards(self.session.active()).len();
            self.card_index = wrap(self.card_index, delta, length);
        }
        cx.notify();
    }

    fn move_result(&mut self, delta: isize, cx: &mut Context<Self>) {
        let length = self.results(cx).len();
        self.selected_result = wrap(self.selected_result, delta, length);
        let mut row = 0;
        let mut remaining = self.selected_result;
        for group in self.groups(cx) {
            row += 1;
            if remaining < group.entries.len() {
                break;
            }
            remaining -= group.entries.len();
            row += group.entries.len();
        }
        self.results_scroll.scroll_to_item(row + remaining);
        cx.notify();
    }

    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.modifiers.control {
            self.session.end_switch();
            self.sync_focus(window, cx);
        }
    }
}

fn wrap(index: usize, delta: isize, length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    (index + delta.rem_euclid(length.cast_signed()).cast_unsigned()) % length
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.session.in_first_run() {
            first_run::view(self, cx)
        } else if self.session.overlay() == Some(&Overlay::Settings) {
            settings_page::view(self, cx)
        } else {
            chrome::main_view(self, window, cx)
        };
        let overlay = match self.session.overlay() {
            Some(Overlay::Search) => Some(search_panel::view(self, cx)),
            Some(Overlay::Cards) => Some(cards::stack(self, cx)),
            Some(Overlay::TaskDetail(key)) => Some(cards::detail(self, &key.clone(), cx)),
            Some(Overlay::Settings) | None => None,
        };
        div()
            .key_context(ROOT)
            .track_focus(&self.root_focus)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::void())
            .text_color(theme::text())
            .font_family(theme::SANS)
            .on_action(cx.listener(|shell, _: &OpenSearch, window, cx| {
                shell.open_overlay(Overlay::Search, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &OpenCards, window, cx| {
                shell.open_overlay(Overlay::Cards, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &OpenSettings, window, cx| {
                shell.open_overlay(Overlay::Settings, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &SwitchFirstMate, window, cx| {
                if !shell.session.in_first_run() {
                    shell.session.switch_recent();
                    shell.show_first_mate(window, cx);
                }
            }))
            .on_action(cx.listener(|shell, _: &PreviousCrew, window, cx| {
                shell.select_crew(-1, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &NextCrew, window, cx| {
                shell.select_crew(1, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &Open, window, cx| shell.open_focused(window, cx)))
            .on_action(cx.listener(|shell, _: &Dismiss, window, cx| shell.dismiss(window, cx)))
            .on_action(cx.listener(|shell, _: &PreviousItem, _, cx| shell.move_item(-1, cx)))
            .on_action(cx.listener(|shell, _: &NextItem, _, cx| shell.move_item(1, cx)))
            .on_action(cx.listener(|shell, _: &PreviousChoice, _, cx| shell.move_result(-1, cx)))
            .on_action(cx.listener(|shell, _: &NextChoice, _, cx| shell.move_result(1, cx)))
            .on_modifiers_changed(cx.listener(Shell::modifiers_changed))
            .child(body)
            .children(overlay)
    }
}
