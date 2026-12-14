use gpui::{AppContext, Context, Entity, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};

use super::Shell;
use crate::pages::{Intent, SettingsTab};
use crate::sources::{RuleDraft, sentence};

pub struct Forms {
    pub search: Entity<InputState>,
    pub what: Entity<InputState>,
    pub only_if: Entity<InputState>,
    pub time: Entity<InputState>,
    pub minutes: Entity<InputState>,
}

impl Forms {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let mut input =
            |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        Self {
            search: input("Search automations"),
            what: input("What should happen"),
            only_if: input("Optional condition"),
            time: input("08:30"),
            minutes: input("30"),
        }
    }

    pub fn watch(&self, window: &mut Window, cx: &mut Context<Shell>) -> Vec<Subscription> {
        let mut subscriptions =
            vec![cx.subscribe_in(&self.search, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })];
        subscriptions.extend(
            [&self.what, &self.only_if, &self.time, &self.minutes].map(|field| {
                cx.subscribe_in(field, window, |shell, _, event, window, cx| {
                    if matches!(
                        event,
                        InputEvent::PressEnter {
                            secondary: true,
                            ..
                        }
                    ) && let SettingsTab::AutomationRule(index) = shell.pages.tab
                    {
                        shell.run_setting(&Intent::TurnOn(index), window, cx);
                    }
                })
            }),
        );
        subscriptions
    }
}

impl Shell {
    pub(super) fn fill_forms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let SettingsTab::AutomationRule(index) = self.pages.tab else {
            return;
        };
        let Some(rule) = self.sources().rules().into_iter().nth(index) else {
            return;
        };
        let time = rule.schedule().1.to_owned();
        for (field, value) in [
            (&self.forms.what, rule.what),
            (&self.forms.only_if, rule.only_if),
            (&self.forms.time, time),
            (&self.forms.minutes, rule.minutes.to_string()),
        ] {
            field.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    fn rule_draft(&self, index: usize, cx: &Context<Self>) -> Option<(RuleDraft, bool)> {
        let rule = self.sources().rules().into_iter().nth(index)?;
        let read = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
        let (frequency, _) = rule.schedule();
        let time = read(&self.forms.time);
        let draft = RuleDraft {
            when: if time.is_empty() {
                frequency.to_owned()
            } else {
                format!("{frequency} at {time}")
            },
            what: read(&self.forms.what),
            only_if: read(&self.forms.only_if),
            minutes: read(&self.forms.minutes).parse().unwrap_or(rule.minutes),
        };
        let dirty = draft.when != rule.when
            || draft.what != rule.what
            || draft.only_if != rule.only_if
            || draft.minutes != rule.minutes;
        Some((draft, dirty))
    }

    pub(super) fn drafted(&self, intent: &Intent, cx: &Context<Self>) -> Option<Intent> {
        match intent {
            Intent::PreviewRule(index) => {
                let (draft, _) = self.rule_draft(*index, cx)?;
                Some(Intent::ShowPreview(sentence(
                    &draft.when,
                    &draft.what,
                    &draft.only_if,
                )))
            }
            Intent::SaveRule(index) => {
                let (draft, _) = self.rule_draft(*index, cx)?;
                Some(Intent::Store(*index, draft))
            }
            Intent::TurnOn(index) => {
                let (draft, dirty) = self.rule_draft(*index, cx)?;
                if dirty {
                    return Some(Intent::Store(*index, draft));
                }
                let rule = self.sources().rules().into_iter().nth(*index)?;
                Some(Intent::Approve(*index, rule.declared()))
            }
            _ => None,
        }
    }

    pub(super) fn settings_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.tab != SettingsTab::Automation || !self.root_focus.is_focused(window) {
            return;
        }
        match key {
            "n" => self.run_setting(
                &Intent::Ask("Create an automation that ".to_owned()),
                window,
                cx,
            ),
            "/" => {
                self.forms
                    .search
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            _ => {}
        }
    }
}
