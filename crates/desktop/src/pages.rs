use crate::flows::{Enrollment, Observe, Profile, Scale, Workload, observe_available};
use crate::model::Provider;
use crate::sources::{
    APP_FONTS, AccountChange, Appearance, CODE_FONTS, DeviceAction, LANGUAGES, ModelSlot,
    ProjectChange, READING_FONTS, RuleChoice, RuleDraft, STYLES, SettingsSources, Visibility,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Appearance,
    Keyboard,
    Panels,
    Projects,
    ProjectPage(usize),
    Intelligence,
    Models,
    Routing,
    Limits,
    Usage,
    Runbooks,
    Automation,
    AutomationRule(usize),
    Integrations,
    Secrets,
    Devices,
    Observe,
}

impl SettingsTab {
    #[must_use]
    pub const fn group(self) -> Self {
        match self {
            Self::ProjectPage(_) => Self::Projects,
            Self::Models | Self::Routing | Self::Limits => Self::Intelligence,
            Self::AutomationRule(_) => Self::Automation,
            tab => tab,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    ReducedMotion,
    CrewModelNames,
    SideBySide,
    KeepMaximized,
    PauseWhenAway,
    NoticeSound,
    GroupCrew,
    Mute,
    Music,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    Open(SettingsTab),
    Theme(usize),
    CardSize(usize),
    NextFont(usize),
    NextStyle,
    NextLanguage,
    Ask(String),
    Size(u16),
    Toggle(Flag),
    Wash(i8),
    Volume(i8),
    AddProject,
    Close,
    Project(usize, ProjectChange),
    RenameProject(usize),
    TagProject(usize),
    Delivery(usize, usize),
    Autonomy(usize, usize),
    Preset(Workload),
    Discover,
    Choose(Profile),
    Authorize,
    CancelPairing,
    Revoke,
    RetryMove,
    Device(String, DeviceAction),
    EndConnection(String),
    RoutingMode(usize),
    Menu(String),
    Model(ModelSlot, String),
    Reasoning(ModelSlot, usize),
    Summarize(usize),
    Reporting(bool),
    Refresh,
    Account(String, AccountChange),
    Period(u16),
    ShowCost(bool),
    UsageWork(usize),
    SortByCost(bool),
    UsageModel(usize),
    MoreTasks,
    EndAccess(String),
    SetAction(String, String, bool),
    CheckIntegration(String),
    RemoveIntegration(String),
    CopySecret(String),
    SaveSecret,
    AddSecret(String, String),
    CheckKeyring,
    DeleteHistory,
    Pause(String, bool),
    ShowCommand(String),
    ShowActions(String),
    CyclePanel(String),
    ResetPanels,
    ToggleRunbook(String),
    ApproveProposal,
    ApproveWording(String),
    DismissProposal,
    PauseAll,
    ResumeAll,
    SetRule(usize, RuleChoice),
    RuleTab(usize),
    PreviewRule(usize),
    SaveRule(usize),
    TurnOn(usize),
    Store(usize, RuleDraft),
    ShowPreview(String),
    DeleteRule(usize),
    CheckProcess(String),
    RemoveProcess(String),
    Approve(usize, String),
    Watch(String, usize),
    PauseWatching,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    Switch(bool, Intent),
    Choice(Vec<(String, Intent)>, usize),
    Button(String, Intent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub icon: &'static str,
    pub label: String,
    pub value: String,
    pub hint: String,
    pub controls: Vec<Control>,
    pub share: Option<u8>,
    pub stepped: bool,
    pub tick: Option<u8>,
    pub pod: Option<Provider>,
    pub dashed: bool,
    pub health: Option<bool>,
    pub alert: bool,
    pub open: Option<Intent>,
}

impl Row {
    fn new(icon: &'static str, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            icon,
            label: label.into(),
            value: value.into(),
            hint: String::new(),
            controls: Vec::new(),
            share: None,
            stepped: false,
            tick: None,
            pod: None,
            dashed: false,
            health: None,
            alert: false,
            open: None,
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    fn control(mut self, control: Control) -> Self {
        self.controls.push(control);
        self
    }

    fn button(self, name: &str, intent: Intent) -> Self {
        self.control(Control::Button(name.to_owned(), intent))
    }

    #[must_use]
    pub fn spoken(&self) -> String {
        if self.value.is_empty() {
            self.label.clone()
        } else {
            format!("{}: {}", self.label, self.value)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Figure {
    Window(Vec<Visibility>, Vec<Visibility>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub heading: String,
    pub tiles: bool,
    pub rows: Vec<Row>,
    pub figure: Option<Figure>,
}

fn list(heading: &str, rows: Vec<Row>) -> Block {
    Block {
        heading: heading.to_owned(),
        tiles: false,
        rows,
        figure: None,
    }
}

fn drawn(heading: &str, figure: Figure) -> Block {
    Block {
        figure: Some(figure),
        ..list(heading, Vec::new())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub title: String,
    pub lede: String,
    pub blocks: Vec<Block>,
    pub split: bool,
}

fn page(title: impl Into<String>, lede: &str, blocks: Vec<Block>) -> Page {
    Page {
        title: title.into(),
        lede: lede.to_owned(),
        blocks: blocks
            .into_iter()
            .filter(|block| !block.rows.is_empty() || block.figure.is_some())
            .collect(),
        split: false,
    }
}

#[derive(Clone, Debug)]
pub struct PageState {
    pub tab: SettingsTab,
    pub period: u16,
    pub shown_command: Option<String>,
    pub shown_actions: Option<String>,
    pub observe: Observe,
    pub menu: Option<String>,
    pub usage: UsageView,
    pub rule: RuleView,
}

#[derive(Clone, Debug, Default)]
pub struct RuleView {
    pub tab: usize,
    pub preview: Option<String>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct UsageView {
    pub dollars: bool,
    pub work: usize,
    pub costliest: bool,
    pub model: usize,
    pub all: bool,
}

impl Default for PageState {
    fn default() -> Self {
        Self {
            tab: SettingsTab::General,
            period: 30,
            shown_command: None,
            shown_actions: None,
            observe: Observe::default(),
            menu: None,
            usage: UsageView::default(),
            rule: RuleView::default(),
        }
    }
}

#[must_use]
pub fn observe_shown(sources: &dyn SettingsSources) -> bool {
    observe_available(sources.build(), sources.observe_preference())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Size(Scale),
    ReduceMotion(bool),
}

fn step(value: u8, delta: i8) -> u8 {
    value.saturating_add_signed(delta).min(100)
}

fn change(sources: &dyn SettingsSources, edit: impl FnOnce(&mut Appearance)) {
    let mut appearance = sources.appearance();
    edit(&mut appearance);
    sources.set_appearance(appearance);
}

fn toggle(sources: &dyn SettingsSources, flag: Flag) -> Effect {
    let mut voice = sources.voice();
    match flag {
        Flag::Mute => voice.muted = !voice.muted,
        Flag::Music => voice.music = !voice.music,
        _ => {}
    }
    sources.set_voice(voice);
    change(sources, |appearance| match flag {
        Flag::ReducedMotion => appearance.reduced_motion = !appearance.reduced_motion,
        Flag::CrewModelNames => appearance.crew_model_names = !appearance.crew_model_names,
        Flag::SideBySide => appearance.side_by_side = !appearance.side_by_side,
        Flag::KeepMaximized => appearance.keep_maximized = !appearance.keep_maximized,
        Flag::PauseWhenAway => appearance.pause_when_away = !appearance.pause_when_away,
        Flag::NoticeSound => appearance.notice_sound = !appearance.notice_sound,
        Flag::GroupCrew => appearance.group_crew = !appearance.group_crew,
        Flag::Mute | Flag::Music => {}
    });
    if flag == Flag::ReducedMotion {
        Effect::ReduceMotion(sources.appearance().reduced_motion)
    } else {
        Effect::None
    }
}

fn pairing(sources: &dyn SettingsSources, edit: impl FnOnce(&mut Enrollment)) {
    if let Some(mut enrollment) = sources.devices().enrollment {
        edit(&mut enrollment);
        sources.set_enrollment(Some(enrollment));
    }
}

fn watch(sources: &dyn SettingsSources, state: &mut PageState, key: &str, index: usize) {
    state.observe.paused = false;
    state.observe.switch(key, index);
    if let Some(trace) = sources.traces().into_iter().find(|trace| trace.key == key) {
        for (sequence, turn) in (1_u64..).zip(trace.turns) {
            let line = turn.message;
            state.observe.apply(key, sequence, &line);
        }
    }
}

fn command(intent: &Intent, sources: &dyn SettingsSources) {
    match intent {
        Intent::RoutingMode(mode) => sources.set_routing_mode(*mode),
        Intent::Model(slot, model) => sources.set_model(*slot, model),
        Intent::Reasoning(slot, reasoning) => sources.set_reasoning(*slot, *reasoning),
        Intent::Summarize(choice) => sources.set_summarize(*choice),
        Intent::Reporting(on) => sources.set_reporting(*on),
        Intent::EndAccess(name) => sources.end_access(name),
        Intent::SetAction(name, action, on) => sources.set_action(name, action, *on),
        Intent::CheckIntegration(name) => sources.check_integration(name),
        Intent::RemoveIntegration(name) => sources.remove_integration(name),
        Intent::AddSecret(name, value) => sources.add_secret(name, value),
        Intent::CheckKeyring => sources.check_keyring(),
        Intent::DeleteHistory => sources.delete_history(),
        Intent::Pause(name, paused) => sources.set_paused(name, *paused),
        Intent::CyclePanel(name) => sources.cycle_panel(name),
        Intent::ResetPanels => sources.reset_panels(),
        Intent::ToggleRunbook(name) => sources.toggle_runbook(name),
        Intent::ApproveProposal => sources.approve_proposal(None),
        Intent::ApproveWording(wording) => sources.approve_proposal(Some(wording)),
        Intent::DismissProposal => sources.dismiss_proposal(),
        Intent::PauseAll => sources.pause_all(),
        Intent::ResumeAll => sources.resume_all(),
        _ => {}
    }
}

fn view(intent: &Intent, state: &mut PageState) {
    match intent {
        Intent::Period(days) => state.period = *days,
        Intent::ShowCost(cost) => state.usage.dollars = *cost,
        Intent::UsageWork(work) => state.usage.work = *work,
        Intent::SortByCost(cost) => state.usage.costliest = *cost,
        Intent::UsageModel(model) => state.usage.model = *model,
        Intent::MoreTasks => state.usage.all = !state.usage.all,
        Intent::ShowCommand(name) => {
            state.shown_command = match state.shown_command.take() {
                Some(shown) if shown == *name => None,
                _ => Some(name.clone()),
            };
        }
        Intent::ShowActions(name) => {
            state.shown_actions = match state.shown_actions.take() {
                Some(shown) if shown == *name => None,
                _ => Some(name.clone()),
            };
        }
        _ => {}
    }
}

fn look(intent: &Intent, sources: &dyn SettingsSources) -> Effect {
    match intent {
        Intent::Theme(theme) => change(sources, |appearance| appearance.theme = *theme),
        Intent::CardSize(size) => change(sources, |appearance| appearance.card_size = *size),
        Intent::NextFont(slot) => change(sources, |appearance| match slot {
            0 => appearance.app_font = (appearance.app_font + 1) % APP_FONTS.len(),
            1 => appearance.reading_font = (appearance.reading_font + 1) % READING_FONTS.len(),
            _ => appearance.code_font = (appearance.code_font + 1) % CODE_FONTS.len(),
        }),
        Intent::NextStyle => change(sources, |appearance| {
            appearance.style = (appearance.style + 1) % STYLES.len();
        }),
        Intent::NextLanguage => change(sources, |appearance| {
            let next = LANGUAGES
                .iter()
                .position(|name| *name == appearance.language)
                .map_or(0, |at| (at + 1) % LANGUAGES.len());
            LANGUAGES
                .get(next)
                .copied()
                .unwrap_or("English")
                .clone_into(&mut appearance.language);
        }),
        Intent::Size(size) => {
            change(sources, |appearance| appearance.scale = *size);
            return Effect::Size(Scale::clamped(*size));
        }
        Intent::Toggle(flag) => return toggle(sources, *flag),
        Intent::Wash(delta) => change(sources, |appearance| {
            appearance.wash = step(appearance.wash, *delta);
        }),
        Intent::Volume(delta) => {
            change(sources, |appearance| {
                appearance.volume = step(appearance.volume, *delta);
            });
            let mut voice = sources.voice();
            voice.volume = sources.appearance().volume;
            sources.set_voice(voice);
        }
        _ => {}
    }
    Effect::None
}

pub fn apply(intent: &Intent, sources: &dyn SettingsSources, state: &mut PageState) -> Effect {
    state.menu = match intent {
        Intent::Menu(name) => state
            .menu
            .take()
            .filter(|open| open == name)
            .map_or_else(|| Some(name.clone()), |_| None),
        _ => None,
    };
    match intent {
        Intent::Open(tab) => {
            state.tab = *tab;
            state.rule = RuleView::default();
        }
        Intent::Theme(..)
        | Intent::CardSize(..)
        | Intent::NextFont(..)
        | Intent::NextStyle
        | Intent::NextLanguage
        | Intent::Size(..)
        | Intent::Toggle(..)
        | Intent::Wash(..)
        | Intent::Volume(..) => return look(intent, sources),
        Intent::Project(project, change) => {
            sources.change_project(*project, change);
            if *change == ProjectChange::Remove {
                state.tab = SettingsTab::Projects;
            }
        }
        Intent::Delivery(project, delivery) => sources.set_delivery(*project, *delivery),
        Intent::Autonomy(project, autonomy) => sources.set_autonomy(*project, *autonomy),
        Intent::Preset(preset) => sources.set_preset(*preset),
        Intent::Discover => sources.set_enrollment(Some(Enrollment::default())),
        Intent::Choose(profile) => pairing(sources, |enrollment| enrollment.request(*profile)),
        Intent::Authorize => pairing(sources, Enrollment::authorize),
        Intent::CancelPairing => pairing(sources, Enrollment::cancel),
        Intent::Revoke => pairing(sources, Enrollment::revoke),
        Intent::Period(..)
        | Intent::ShowCost(..)
        | Intent::UsageWork(..)
        | Intent::SortByCost(..)
        | Intent::UsageModel(..)
        | Intent::MoreTasks
        | Intent::ShowCommand(..)
        | Intent::ShowActions(..) => view(intent, state),
        Intent::RetryMove => sources.retry_move(),
        Intent::Device(name, action) => sources.device_action(name, *action),
        Intent::EndConnection(address) => sources.end_connection(address),
        Intent::Refresh => sources.refresh_accounts(),
        Intent::Account(id, change) => sources.change_account(id, *change),
        Intent::RoutingMode(..)
        | Intent::Model(..)
        | Intent::Reasoning(..)
        | Intent::Summarize(..)
        | Intent::Reporting(..)
        | Intent::EndAccess(..)
        | Intent::SetAction(..)
        | Intent::CheckIntegration(..)
        | Intent::RemoveIntegration(..)
        | Intent::AddSecret(..)
        | Intent::CheckKeyring
        | Intent::DeleteHistory
        | Intent::Pause(..)
        | Intent::CyclePanel(..)
        | Intent::ResetPanels
        | Intent::ToggleRunbook(..)
        | Intent::ApproveProposal
        | Intent::ApproveWording(..)
        | Intent::DismissProposal
        | Intent::PauseAll
        | Intent::ResumeAll => command(intent, sources),
        Intent::SetRule(rule, choice) => sources.choose_rule(*rule, choice),
        Intent::RuleTab(tab) => state.rule.tab = *tab,
        Intent::Store(rule, draft) => sources.save_rule(*rule, draft),
        Intent::ShowPreview(text) => state.rule.preview = Some(text.clone()),
        Intent::DeleteRule(rule) => {
            sources.delete_rule(*rule);
            state.tab = SettingsTab::Automation;
        }
        Intent::CheckProcess(name) => sources.check_process(name),
        Intent::RemoveProcess(name) => sources.remove_process(name),
        Intent::Approve(rule, declared) => {
            let _exact = sources.approve(*rule, declared);
        }
        Intent::Watch(key, index) => watch(sources, state, key, *index),
        Intent::PauseWatching => state.observe.paused = !state.observe.paused,
        Intent::Menu(_)
        | Intent::AddProject
        | Intent::Close
        | Intent::RenameProject(_)
        | Intent::TagProject(_)
        | Intent::Ask(_)
        | Intent::PreviewRule(_)
        | Intent::SaveRule(_)
        | Intent::TurnOn(_)
        | Intent::CopySecret(_)
        | Intent::SaveSecret => {}
    }
    Effect::None
}

#[must_use]
pub fn build(sources: &dyn SettingsSources, state: &PageState) -> Option<Page> {
    Some(match state.tab {
        SettingsTab::General
        | SettingsTab::Appearance
        | SettingsTab::Keyboard
        | SettingsTab::Intelligence
        | SettingsTab::Models
        | SettingsTab::Routing
        | SettingsTab::Limits
        | SettingsTab::Usage
        | SettingsTab::Runbooks
        | SettingsTab::Automation
        | SettingsTab::AutomationRule(_)
        | SettingsTab::Integrations
        | SettingsTab::Secrets
        | SettingsTab::Devices
        | SettingsTab::Projects
        | SettingsTab::ProjectPage(_)
        | SettingsTab::Observe => return None,
        SettingsTab::Panels => panels(sources),
    })
}

fn panels(sources: &dyn SettingsSources) -> Page {
    let entries = sources.panel_entries();
    let side = |right: bool| {
        entries
            .iter()
            .filter(|panel| panel.right == right)
            .map(|panel| panel.visibility)
            .collect::<Vec<_>>()
    };
    let rail = |right: bool| {
        entries
            .iter()
            .filter(|panel| panel.right == right)
            .map(|panel| {
                let side = if right { "right rail" } else { "left rail" };
                Row::new(
                    "monitor",
                    &panel.name,
                    format!("{side}, {}", panel.visibility.name()),
                )
                .hint(panel.empty_note.clone().unwrap_or_default())
                .button(
                    panel.visibility.name(),
                    Intent::CyclePanel(panel.name.clone()),
                )
            })
            .collect()
    };
    page(
        "Panels",
        "Choose what stays beside the first mate.",
        vec![
            drawn("Window", Figure::Window(side(false), side(true))),
            list("Left", rail(false)),
            list("Right", rail(true)),
            list(
                "Defaults",
                vec![Row::new("general", "Layout", "").button("Reset panels", Intent::ResetPanels)],
            ),
        ],
    )
}
