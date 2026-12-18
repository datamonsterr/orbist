use gpui::{AppContext, ClipboardItem, Context, Entity, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};

use super::Shell;
use crate::pages::{Intent, SettingsTab};
use crate::sources::{ProjectChange, RuleDraft, sentence};

pub struct Forms {
    pub mcp_name: Entity<InputState>,
    pub endpoint: Entity<InputState>,
    pub arguments: Entity<InputState>,
    pub import_source: Entity<InputState>,
    pub import_destination: Entity<InputState>,
    pub destination: Entity<InputState>,
    pub recovery_kit: Entity<InputState>,
    pub search: Entity<InputState>,
    pub what: Entity<InputState>,
    pub only_if: Entity<InputState>,
    pub time: Entity<InputState>,
    pub minutes: Entity<InputState>,
    pub base: Entity<InputState>,
    pub account_value: Entity<InputState>,
    pub api_key: Entity<InputState>,
    pub secret_name: Entity<InputState>,
    pub secret_value: Entity<InputState>,
    pub search_provider: Entity<InputState>,
    pub search_endpoint: Entity<InputState>,
    pub search_api_key: Entity<InputState>,
    pub cap: Entity<InputState>,
    pub rename: Entity<InputState>,
    pub tag: Entity<InputState>,
    pub task_key: Entity<InputState>,
    pub workspace: Entity<InputState>,
    pub repo: Entity<InputState>,
    pub move_repo: Entity<InputState>,
    pub spec_path: Entity<InputState>,
    pub shared_instructions: Entity<InputState>,
    pub private_instructions: Entity<InputState>,
}

impl Forms {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        orbist_trace::skip!("Creates empty form input entities for settings views");
        let mut input = |hint: &'static str, masked: bool| {
            cx.new(|cx| InputState::new(window, cx).masked(masked).placeholder(hint))
        };
        Self {
            mcp_name: input(tr!("Integration name"), false),
            endpoint: input(tr!("Absolute program path or HTTPS URL"), false),
            arguments: input(tr!("JSON arguments"), false),
            import_source: input(tr!("Source folder on this computer"), false),
            import_destination: input(tr!("Leave blank to choose automatically"), false),
            destination: input(tr!("Destination ID"), false),
            recovery_kit: input(tr!("Recovery kit"), true),
            search: input(tr!("Search automations"), false),
            what: input(tr!("What should happen"), false),
            only_if: input(tr!("Optional condition"), false),
            time: input("08:30", false),
            minutes: input("30", false),
            base: input("https://example.com/v1", false),
            account_value: input("", false),
            api_key: input(tr!("API key"), true),
            secret_name: input(tr!("NAME"), false),
            secret_value: input(tr!("Value"), true),
            search_provider: input(tr!("Service name"), false),
            search_endpoint: input(tr!("Endpoint URL (optional)"), false),
            search_api_key: input(tr!("API key (optional)"), true),
            cap: input("0", false),
            rename: input(tr!("Project name"), false),
            tag: input(tr!("New tag"), false),
            task_key: input(tr!("INF"), false),
            workspace: input(tr!("Workspace name"), false),
            repo: input(tr!("Repository folder"), false),
            move_repo: input(tr!("Destination folder"), false),
            spec_path: input("docs/product.md", false),
            shared_instructions: input(tr!("Shared AGENTS.md rules"), false),
            private_instructions: input(tr!("Private rules on this computer"), false),
        }
    }

    pub fn watch(&self, window: &mut Window, cx: &mut Context<Shell>) -> Vec<Subscription> {
        orbist_trace::skip!("Subscribe to edits without logging private form values");
        let mut subscriptions =
            vec![cx.subscribe_in(&self.search, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })];
        subscriptions.push(cx.subscribe_in(
            &self.import_source,
            window,
            |shell, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    shell.pages.import.clear();
                    shell.pages.import.source = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &self.import_destination,
            window,
            |shell, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    shell.pages.import.destination = input.read(cx).value().to_string();
                    shell.pages.import.result = None;
                    cx.notify();
                }
            },
        ));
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
        orbist_trace::skip!("Populates input entities from current settings for editing");
        if self.pages.tab == SettingsTab::Projects {
            let path = self.sources().projects_home();
            self.forms
                .destination
                .update(cx, |input, cx| input.set_value(path, window, cx));
            let key = self.sources().task_key();
            self.forms
                .task_key
                .update(cx, |input, cx| input.set_value(key, window, cx));
        }
        if let SettingsTab::ProjectPage(index) = self.pages.tab
            && let Some(settings) = self.sources().projects().into_iter().nth(index)
        {
            self.forms.cap.update(cx, |input, cx| {
                input.set_value(
                    settings
                        .cap
                        .map_or_else(String::new, |amount| amount.to_string()),
                    window,
                    cx,
                );
            });
            self.forms.rename.update(cx, |input, cx| {
                input.set_value(settings.project.name, window, cx);
            });
            self.forms.spec_path.update(cx, |input, cx| {
                input.set_value(settings.spec, window, cx);
            });
            self.forms.shared_instructions.update(cx, |input, cx| {
                input.set_value(settings.shared_instructions, window, cx);
            });
            self.forms.private_instructions.update(cx, |input, cx| {
                input.set_value(settings.private_instructions, window, cx);
            });
        }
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
                tr!("{frequency} at {time}", frequency = frequency, time = time)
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
        orbist_trace::skip!("Drafted field contents remain private until submission");
        match intent {
            Intent::EditLimit(node, key, field) => Some(Intent::Limit(
                node.clone(),
                key,
                field.read(cx).value().trim().to_owned(),
            )),
            Intent::RenameDevice(name, field) | Intent::AddressDevice(name, field) => {
                let value = field.read(cx).value().trim().to_owned();
                let action = if matches!(intent, Intent::RenameDevice(..)) {
                    crate::sources::DeviceAction::Rename(value.clone())
                } else {
                    crate::sources::DeviceAction::ChangeAddress(value.clone())
                };
                (!value.is_empty()).then_some(Intent::Device(name.clone(), action))
            }
            Intent::RunHeavy(field) => {
                let command = field.read(cx).value().trim().to_owned();
                (!command.is_empty()).then_some(Intent::HeavyRun(command))
            }
            Intent::SetCap(index) => {
                orbist_trace::skip!("Parses unsigned ledger units before saving the project");
                self.forms
                    .cap
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .ok()
                    .map(|amount| Intent::Project(*index, ProjectChange::Cap(amount)))
            }
            Intent::RenameProject(index) => {
                let name = self.forms.rename.read(cx).value().trim().to_owned();
                (!name.is_empty()).then_some(Intent::Project(*index, ProjectChange::Rename(name)))
            }
            Intent::TagProject(index) => {
                let tag = self.forms.tag.read(cx).value().trim().to_owned();
                (!tag.is_empty()).then_some(Intent::Project(*index, ProjectChange::Tag(tag)))
            }
            Intent::SaveSpecPath(index) => {
                let path = self.forms.spec_path.read(cx).value().trim().to_owned();
                (!path.is_empty()).then_some(Intent::Project(*index, ProjectChange::SpecPath(path)))
            }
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

    fn save_account(&mut self, cx: &Context<Self>) -> Option<Intent> {
        orbist_trace::skip!("Account settings and labels stay out of traces");
        let (id, setting) = self.pages.account_edit.clone()?;
        let value = self.forms.account_value.read(cx).value().to_string();
        self.pages.settings_error = self.sources().configure_account(&id, setting, value).err();
        self.pages
            .settings_error
            .is_none()
            .then_some(Intent::CancelAccount)
    }

    pub(super) fn secret_entry(
        &mut self,
        intent: &Intent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Intent> {
        orbist_trace::skip!("Reads transient credentials and clears the input");
        match intent {
            Intent::ReadCode(session, field) => {
                let code = field.read(cx).value().trim().to_owned();
                if code.is_empty() {
                    return None;
                }
                field.update(cx, |input, cx| input.set_value("", window, cx));
                Some(Intent::SignIn(crate::sources::SignIn::Submit(
                    session.clone(),
                    code,
                )))
            }
            Intent::EditAccount(..) | Intent::CancelAccount => {
                self.forms
                    .account_value
                    .update(cx, |input, cx| input.set_value("", window, cx));
                None
            }
            Intent::SaveAccount => self.save_account(cx),
            Intent::CustomEndpoint(_) => {
                self.forms
                    .api_key
                    .update(cx, |input, cx| input.set_value("", window, cx));
                None
            }
            Intent::ConnectEndpoint => {
                let base = self.forms.base.read(cx).value().trim().to_owned();
                let key = self.forms.api_key.read(cx).value().to_string();
                self.forms
                    .api_key
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.pages.vault_notice = Some(
                    match self.pages.pi_provider {
                        Some(provider) => self.sources().pi_key(provider, key),
                        None => self.sources().custom_endpoint(&base, key),
                    }
                    .map_or_else(|error| error, |()| tr!("Connected · key saved").into()),
                );
                None
            }
            Intent::SaveSecret => {
                let name = self.forms.secret_name.read(cx).value().trim().to_owned();
                let value = self.forms.secret_value.read(cx).value().to_string();
                if name.is_empty() || value.is_empty() {
                    return None;
                }
                for field in [&self.forms.secret_name, &self.forms.secret_value] {
                    field.update(cx, |input, cx| input.set_value("", window, cx));
                }
                self.pages.settings_error = self.sources().add_secret(&name, &value).err();
                None
            }
            Intent::SaveSearchService => {
                let name = self
                    .forms
                    .search_provider
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned();
                let endpoint = self
                    .forms
                    .search_endpoint
                    .read(cx)
                    .value()
                    .trim()
                    .to_owned();
                let api_key = self.forms.search_api_key.read(cx).value().trim().to_owned();
                if name.is_empty() {
                    return None;
                }
                for field in [
                    &self.forms.search_provider,
                    &self.forms.search_endpoint,
                    &self.forms.search_api_key,
                ] {
                    field.update(cx, |input, cx| input.set_value("", window, cx));
                }
                Some(Intent::ConfigureSearchService {
                    name,
                    endpoint,
                    api_key: (!api_key.is_empty()).then_some(api_key),
                })
            }
            Intent::CopySecret(name) => {
                if let Some(value) = self.sources().secret_value(name) {
                    cx.write_to_clipboard(ClipboardItem::new_string(value));
                }
                None
            }
            _ => None,
        }
    }

    pub(super) fn settings_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::skip!("Settings keyboard shortcut dispatch");
        if self.pages.tab != SettingsTab::Automation || !self.root_focus.is_focused(window) {
            return;
        }
        match key {
            "n" => self.run_setting(&Intent::CreateRule, window, cx),
            "/" => {
                self.forms
                    .search
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            _ => {}
        }
    }
}
