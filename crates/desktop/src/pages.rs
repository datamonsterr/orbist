use crate::flows::{Enrollment, Observe, Profile, Scale, Workload, observe_available};
use crate::locale::LOCALES;
use crate::sources::{
    APP_FONTS, AccountChange, Appearance, CODE_FONTS, DeviceAction, ModelSlot, ProjectChange,
    READING_FONTS, RuleChoice, RuleDraft, STYLES, SettingsSources, System1Config,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, strum_macros::AsRefStr)]
#[strum(serialize_all = "snake_case")]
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
    PersonalCloud,
    DeviceHealth(usize),
    MachineSetup(usize),
    Observe,
}

pub const PHONE_DIALOG: &str = "Add a phone";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Crumb {
    Named(&'static str),
    Detail,
}

impl SettingsTab {
    #[must_use]
    pub const fn group(self) -> Self {
        orbist_trace::skip!("Pure page group lookup");
        match self {
            Self::PersonalCloud | Self::DeviceHealth(_) | Self::MachineSetup(_) => Self::Devices,
            Self::ProjectPage(_) => Self::Projects,
            Self::Models | Self::Routing | Self::Limits => Self::Intelligence,
            Self::AutomationRule(_) => Self::Automation,
            Self::General
            | Self::Appearance
            | Self::Keyboard
            | Self::Panels
            | Self::Projects
            | Self::Intelligence
            | Self::Usage
            | Self::Runbooks
            | Self::Automation
            | Self::Integrations
            | Self::Secrets
            | Self::Devices
            | Self::Observe => self,
        }
    }

    #[must_use]
    pub const fn crumb(self) -> Crumb {
        orbist_trace::skip!("Pure breadcrumb label lookup");
        match self {
            Self::General => Crumb::Named("General"),
            Self::Appearance => Crumb::Named("Appearance"),
            Self::Keyboard => Crumb::Named("Keyboard"),
            Self::Panels => Crumb::Named("Panels"),
            Self::Projects => Crumb::Named("Projects"),
            Self::Intelligence => Crumb::Named("Intelligence"),
            Self::Models => Crumb::Named("Models"),
            Self::Routing => Crumb::Named("Routing"),
            Self::Limits => Crumb::Named("Limits"),
            Self::Usage => Crumb::Named("Usage"),
            Self::Runbooks => Crumb::Named("Runbooks"),
            Self::Automation => Crumb::Named("Automation"),
            Self::Integrations => Crumb::Named("Integrations"),
            Self::Secrets => Crumb::Named("Secrets"),
            Self::Devices => Crumb::Named("Devices"),
            Self::PersonalCloud => Crumb::Named("Personal cloud"),
            Self::Observe => Crumb::Named("Observe"),
            Self::ProjectPage(_)
            | Self::AutomationRule(_)
            | Self::DeviceHealth(_)
            | Self::MachineSetup(_) => Crumb::Detail,
        }
    }

    #[must_use]
    pub fn path(self) -> Vec<(Crumb, Self)> {
        orbist_trace::skip!("Pure navigation path derived from the page group");
        let section = self.group();
        let mut path = vec![
            (Crumb::Named("Settings"), Self::General),
            (section.crumb(), section),
        ];
        if self != section {
            path.push((self.crumb(), self));
        }
        path
    }

    #[must_use]
    pub fn parent(self) -> Option<Self> {
        orbist_trace::skip!("Pure navigation lookup used by the Escape key");
        let path = self.path();
        if path.len() > 2 {
            path.iter().rev().nth(1).map(|(_, tab)| *tab)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn children(self) -> &'static [Self] {
        orbist_trace::skip!("Pure list of fixed child pages");
        match self {
            Self::Devices => &[Self::PersonalCloud],
            Self::Intelligence => &[Self::Models, Self::Routing, Self::Limits],
            _ => &[],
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

#[derive(Clone, Debug, PartialEq, Eq, strum_macros::AsRefStr)]
#[strum(serialize_all = "snake_case")]
pub enum Intent {
    Update(crate::updates::Action),
    Open(SettingsTab),
    Cloud(crate::cloud::Action),
    ReviewConfiguration(String, crate::configuration::Operation),
    Configuration(String, crate::configuration::Operation),
    Theme(usize),
    CardSize(usize),
    NextFont(usize),
    NextStyle,
    NextLanguage,
    Ask(String),
    NeedsAccount,
    SignIn(crate::sources::SignIn),
    ReadCode(String, gpui::Entity<gpui_component::input::InputState>),
    OpenSignInUrl(String),
    CopySignIn(String),
    Size(u16),
    Toggle(Flag),
    Wash(i8),
    Volume(i8),
    SaveProjectDefaults(bool),
    AddProject,
    Close,
    Project(usize, ProjectChange),
    SetCap(usize),
    RenameProject(usize),
    TagProject(usize),
    WorkspaceCreate,
    WorkspaceSwitch(String),
    AddRepository(usize),
    RemoveRepository(usize, usize),
    MoveRepository(usize, usize),
    SelectRepository(usize, usize),
    SaveSpecPath(usize),
    SaveInstructions(usize),
    CheckDrift(usize),
    ApproveSuggestion {
        project: u64,
        kind: String,
        subject: String,
        personal: bool,
        receipt: String,
    },
    DismissSuggestion {
        project: u64,
        kind: String,
        subject: String,
    },
    UndoPreference(String),
    PromotePreference(String),
    Appearance(usize, [u8; 2]),
    Delivery(usize, usize),
    Autonomy(usize, usize),
    Preset(Workload),
    EditLimit(
        Option<String>,
        &'static str,
        gpui::Entity<gpui_component::input::InputState>,
    ),
    Limit(Option<String>, &'static str, String),
    Discover,
    DecideDesktop(orbist_protocol::DesktopRequest, bool),
    InvitePhone,
    RevokeInvites,
    CopyInvite(String),
    Choose(Profile),
    Authorize,
    CancelPairing,
    Revoke,
    SetStandaloneHomes(String, bool),
    ResolveSettingConflict {
        node: String,
        key: String,
        keep_ours: bool,
    },
    PreviewImportHome,
    ImportHome,
    ClearImportPreview,
    ImportLocal(bool),
    ToggleImportAck,
    RetryMove,
    CancelHomeMove(String),
    PromptTakeover,
    ConfirmTakeover,
    CancelTakeover,
    PlannedTakeover(String),
    Device(String, DeviceAction),
    RenameDevice(String, gpui::Entity<gpui_component::input::InputState>),
    AddressDevice(String, gpui::Entity<gpui_component::input::InputState>),
    EndConnection(String),
    ProviderMode(String, bool),
    RoutingMode(usize),
    RunLimits(Box<orbist_engine::execution::limits::Limits>),
    Menu(String),
    Model(ModelSlot, String),
    Reasoning(ModelSlot, usize),
    Summarize(usize),
    System1(System1Config),
    Fleet(orbist_protocol::fleet::Action),
    Reporting(bool),
    ApproveReporting,
    DeclineReporting,
    StartFreeze,
    StopFreeze,
    ExportCorpus,
    Refresh,
    EditAccount(String, orbist_protocol::local::AccountSetting),
    SaveAccount,
    CancelAccount,
    Account(String, AccountChange),
    Login {
        mode: String,
        account: Option<String>,
    },
    Period(u16),
    ShowCost(bool),
    SavingsSource(usize),
    UsageWork(usize),
    SortByCost(bool),
    UsageModel(usize),
    MoreTasks,
    RevokeAlways(String),
    EndAccess(String),
    SetAction(String, String, bool),
    EditMcp(String),
    SaveMcp,
    Policy(String, String, bool),
    RunMcp(String, String, bool),
    ConfirmMcp,
    CheckIntegration(String),
    RemoveIntegration(String),
    CopySecret(String),
    SaveSecret,
    CheckKeyring,
    DeleteHistory,
    ExportHistory,
    RunHeavy(gpui::Entity<gpui_component::input::InputState>),
    HeavyRun(String),
    HeavyStop,
    ReviewHistory(bool),
    CheckSecret(String),
    CustomEndpoint(Option<&'static str>),
    ConnectEndpoint,
    Pause(String, bool),
    ShowCommand(String),
    ShowActions(String),
    CyclePanel(String),
    MovePanel(String, bool, bool),
    RemovePanel(String),
    ResetPanels,
    CopyRunbook(String),
    ToggleRunbook(String),
    ApproveProposal,
    ApproveWording(String),
    DismissProposal,
    CreateRule,
    PauseRule(usize, bool),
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
    PromptFsevents,
    ConfirmFsevents,
    CancelFsevents,
    Approve(usize, String),
    Watch(String, usize),
    PauseWatching,
    General(crate::sources::GeneralChoice),
    PromptPurge,
    ConfirmPurge,
    PromptReset,
    ConfirmReset,
    PromptRemoval(bool),
    ConfirmRemoval(bool),
    CancelDestructive,
    ToggleRecoveryGuide,
    MediaForm(Option<orbist_protocol::MediaKind>),
    SaveSearchService,
    ConfigureSearchService {
        name: String,
        endpoint: String,
        api_key: Option<String>,
    },
    WithdrawMedia(orbist_protocol::MediaKind),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DestructivePrompt {
    Purge { preview: Option<usize> },
    Reset,
    Removal(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeoverPrompt {
    Hidden,
    Confirm,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub(crate) struct ImportPreview {
    pub warning: String,
    pub files: Vec<String>,
    pub profiles: Vec<String>,
    pub tools: std::collections::BTreeMap<String, String>,
    pub omitted: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct HomeImport {
    pub source: String,
    pub destination: String,
    pub local: bool,
    pub preview: Option<ImportPreview>,
    pub acknowledged: bool,
    pub result: Option<Result<String, String>>,
}

impl HomeImport {
    pub fn clear(&mut self) {
        orbist_trace::skip!("Discard the review without recording private import data");
        self.preview = None;
        self.acknowledged = false;
        self.result = None;
    }

    pub fn ready(&self) -> bool {
        orbist_trace::skip!("Read-only import eligibility check");
        self.preview.is_some() && (!self.local || self.acknowledged)
    }
}

#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct PageState {
    pub(crate) import: HomeImport,
    pub settings_error: Option<String>,
    pub history_confirmation: Option<bool>,
    pub account_edit: Option<(String, orbist_protocol::local::AccountSetting)>,
    pub custom_endpoint: bool,
    pub pi_provider: Option<&'static str>,
    pub vault_notice: Option<String>,
    pub tab: SettingsTab,
    pub cloud: crate::cloud::State,
    pub period: u16,
    pub pending_mcp: Option<(String, String, serde_json::Value)>,
    pub mcp_result: Option<String>,
    pub shown_command: Option<String>,
    pub shown_actions: Option<String>,
    pub observe: Observe,
    pub menu: Option<String>,
    pub confirming_retry: bool,
    pub takeover: TakeoverPrompt,
    pub confirming_fsevents: bool,
    pub recovery_guide: bool,
    pub media_form: Option<orbist_protocol::MediaKind>,
    pub destructive: Option<DestructivePrompt>,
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
    pub savings_source: usize,
    pub work: usize,
    pub costliest: bool,
    pub model: usize,
    pub all: bool,
}

impl PageState {
    pub(crate) fn open(&mut self, tab: SettingsTab, sources: &dyn SettingsSources) {
        self.history_confirmation = None;
        self.account_edit = None;
        self.custom_endpoint = false;
        self.vault_notice = None;
        orbist_trace::skip!(
            "PageState::open is a storage helper and its caller records the resulting transition"
        );
        self.pending_mcp = None;
        self.mcp_result = None;
        self.tab = tab;
        self.settings_error = None;
        self.confirming_fsevents = false;
        self.media_form = None;
        self.rule = RuleView::default();
        self.cloud.open(tab, sources);
    }
    pub(crate) fn has_tab_stops(&self) -> bool {
        orbist_trace::skip!(
            "PageState::has_tab_stops is a pure read over its arguments and records nothing"
        );
        matches!(
            self.tab,
            SettingsTab::General
                | SettingsTab::Appearance
                | SettingsTab::Intelligence
                | SettingsTab::Models
                | SettingsTab::Usage
                | SettingsTab::Projects
                | SettingsTab::ProjectPage(_)
        ) || self.tab.group() == SettingsTab::Devices
    }
}
impl Default for PageState {
    fn default() -> Self {
        orbist_trace::skip!(
            "<PageState as Default>::default only builds an in-memory value and no transition happens"
        );
        Self {
            tab: SettingsTab::General,
            import: HomeImport::default(),
            settings_error: None,
            history_confirmation: None,
            account_edit: None,
            custom_endpoint: false,
            pi_provider: None,
            vault_notice: None,
            cloud: crate::cloud::State::default(),
            period: 30,
            pending_mcp: None,
            mcp_result: None,
            shown_command: None,
            shown_actions: None,
            observe: Observe::default(),
            menu: None,
            confirming_retry: false,
            takeover: TakeoverPrompt::Hidden,
            confirming_fsevents: false,
            recovery_guide: false,
            media_form: None,
            destructive: None,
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
    orbist_trace::skip!("Maps a page command to a page-state change with no side effect");
    match intent {
        Intent::RoutingMode(mode) => sources.set_routing_mode(*mode),
        Intent::Model(slot, model) => sources.set_model(*slot, model),
        Intent::Reasoning(slot, reasoning) => sources.set_reasoning(*slot, *reasoning),
        Intent::Summarize(choice) => sources.set_summarize(*choice),
        Intent::Reporting(on) => sources.set_reporting(*on),
        Intent::RevokeAlways(id) => sources.revoke_always(id),
        Intent::ApproveReporting => sources.approve_reporting(),
        Intent::DeclineReporting => sources.decline_reporting(),
        Intent::StartFreeze => sources.start_freeze(),
        Intent::StopFreeze => sources.stop_freeze(),
        Intent::ExportCorpus => sources.export_corpus(),
        Intent::EndAccess(name) => sources.end_access(name),
        Intent::SetAction(name, action, on) => sources.set_action(name, action, *on),
        Intent::CheckIntegration(name) => sources.check_integration(name),
        Intent::RemoveIntegration(name) => sources.remove_integration(name),
        Intent::CheckKeyring => sources.check_keyring(),

        Intent::Pause(name, paused) => sources.set_paused(name, *paused),
        Intent::CyclePanel(name) => sources.cycle_panel(name),
        Intent::ResetPanels => sources.reset_panels(),
        Intent::MovePanel(name, right, bottom) => sources.move_panel(name, *right, *bottom),
        Intent::RemovePanel(name) => sources.remove_panel(name),
        Intent::CopyRunbook(name) => sources.copy_runbook(name),
        Intent::ToggleRunbook(name) => sources.toggle_runbook(name),
        Intent::Approve(rule, declared) => {
            let _exact = sources.approve(*rule, declared);
        }
        Intent::ApproveProposal => sources.approve_proposal(None),
        Intent::ApproveWording(wording) => sources.approve_proposal(Some(wording)),
        Intent::DismissProposal => sources.dismiss_proposal(),
        Intent::CreateRule => sources.create_rule(),
        Intent::PauseRule(index, paused) => sources.pause_rule(*index, *paused),
        Intent::PauseAll => sources.pause_all(),
        Intent::ResumeAll => sources.resume_all(),
        _ => {}
    }
}

fn view(intent: &Intent, state: &mut PageState) {
    match intent {
        Intent::Period(days) => state.period = *days,
        Intent::ShowCost(cost) => state.usage.dollars = *cost,
        Intent::SavingsSource(source) => state.usage.savings_source = *source,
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
    orbist_trace::skip!("Appearance choices trace where the setting is applied");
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
            let next = LOCALES
                .iter()
                .position(|(name, _)| *name == appearance.language)
                .map_or(0, |at| (at + 1) % LOCALES.len());
            LOCALES
                .get(next)
                .map_or("English", |&(name, _)| name)
                .clone_into(&mut appearance.language);
            crate::locale::choose(&appearance.language);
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

fn toggle_menu(intent: &Intent, state: &mut PageState) {
    orbist_trace::skip!("Menu state toggle; the caller records the intent");
    state.menu = match intent {
        Intent::Menu(name) => state
            .menu
            .take()
            .filter(|open| open == name)
            .map_or_else(|| Some(name.clone()), |_| None),
        Intent::CopyInvite(_) if state.menu.as_deref() == Some(PHONE_DIALOG) => state.menu.take(),
        _ => None,
    };
}

fn change_project(
    sources: &dyn SettingsSources,
    state: &mut PageState,
    project: usize,
    change: &ProjectChange,
) {
    orbist_trace::skip!("The project change is recorded by the settings source");
    sources.change_project(project, change);
    if *change == ProjectChange::Remove {
        state.tab = SettingsTab::Projects;
    }
}

#[allow(clippy::too_many_lines)]
pub fn apply(intent: &Intent, sources: &dyn SettingsSources, state: &mut PageState) -> Effect {
    orbist_trace::skip!("Pure page-state reducer for view navigation");
    toggle_menu(intent, state);
    match intent {
        Intent::Fleet(action) => state.settings_error = sources.fleet_action(action).err(),
        Intent::System1(config) => state.settings_error = sources.edit_system1(config).err(),
        Intent::Cloud(action) => state.cloud.apply(action, sources),
        Intent::Open(tab) => state.open(*tab, sources),
        Intent::Theme(..)
        | Intent::CardSize(..)
        | Intent::NextFont(..)
        | Intent::NextStyle
        | Intent::NextLanguage
        | Intent::Size(..)
        | Intent::Toggle(..)
        | Intent::Wash(..)
        | Intent::Volume(..) => return look(intent, sources),
        Intent::Project(project, change) => change_project(sources, state, *project, change),
        Intent::Appearance(index, pair) => sources.set_project_appearance(*index, *pair),
        Intent::Delivery(project, delivery) => sources.set_delivery(*project, *delivery),
        Intent::Autonomy(project, autonomy) => sources.set_autonomy(*project, *autonomy),
        Intent::Limit(node, key, value) => {
            state.settings_error = sources.set_limit(node.clone(), key, value).err();
        }
        Intent::Preset(preset) => sources.set_preset(*preset),
        Intent::Discover => {
            state.settings_error = sources.discover_devices().err();
        }
        Intent::DecideDesktop(request, allow) => sources.decide_desktop(request, *allow),
        Intent::InvitePhone => {
            sources.invite_phone();
            state.menu = Some(PHONE_DIALOG.to_owned());
        }
        Intent::RevokeInvites => sources.revoke_invites(),
        Intent::Choose(profile) => pairing(sources, |enrollment| enrollment.request(*profile)),
        Intent::Authorize => {
            let board = sources.devices();
            if let Some(profile) = board.enrollment.and_then(|item| item.chosen) {
                let candidate = board.discovered.into_iter().next();
                let name = candidate
                    .as_ref()
                    .map_or("worker", |item| item.name.as_str());
                let addr = candidate.as_ref().map(|item| item.address.as_str());
                let fp = candidate.as_ref().map(|item| item.fingerprint.as_str());
                if let Err(err) = sources.authorize_pairing(name, profile.into(), addr, fp) {
                    state.settings_error = Some(err);
                }
            }
            pairing(sources, Enrollment::authorize);
        }
        Intent::CancelPairing => {
            if let Some(pair) = sources.devices().pairing
                && let Err(err) = sources.cancel_pairing(&pair.offer_id)
            {
                state.settings_error = Some(err);
            }
            pairing(sources, Enrollment::cancel);
        }
        Intent::Revoke => {
            if let Some(pair) = sources.devices().pairing
                && let Err(err) = sources.revoke_pairing(&pair.device_name)
            {
                state.settings_error = Some(err);
            }
            pairing(sources, Enrollment::revoke);
        }
        Intent::SetStandaloneHomes(node, enabled) => {
            state.settings_error = sources.set_standalone_homes(node, *enabled).err();
        }
        Intent::ResolveSettingConflict {
            node,
            key,
            keep_ours,
        } => {
            state.settings_error = sources
                .resolve_setting_conflict(node, key, *keep_ours)
                .err();
        }
        Intent::ClearImportPreview => state.import.clear(),
        Intent::ImportLocal(local) => {
            if state.import.local != *local {
                state.import.clear();
                state.import.local = *local;
            }
        }
        Intent::ToggleImportAck => {
            if state.import.local && state.import.preview.is_some() {
                state.import.acknowledged = !state.import.acknowledged;
            }
        }
        Intent::PreviewImportHome => {
            let import = &mut state.import;
            import.clear();
            match sources
                .preview_import_home(&import.source, import.local)
                .and_then(|value| {
                    serde_json::from_value(value)
                        .map_err(|_| tr!("Invalid import reply").to_owned())
                }) {
                Ok(preview) => import.preview = Some(preview),
                Err(error) => import.result = Some(Err(error)),
            }
        }
        Intent::ImportHome => {
            let import = &mut state.import;
            if import.ready() {
                let result = sources
                    .import_home(
                        &import.source,
                        &import.destination,
                        import.local,
                        import.acknowledged,
                        false,
                    )
                    .and_then(|value| {
                        value["destination"]
                            .as_str()
                            .filter(|_| value["applied"] == true)
                            .map(str::to_owned)
                            .ok_or_else(|| tr!("Invalid import reply").to_owned())
                    });
                if result.is_ok() {
                    import.clear();
                }
                import.result = Some(result);
            }
        }
        Intent::Period(..)
        | Intent::ShowCost(..)
        | Intent::SavingsSource(..)
        | Intent::UsageWork(..)
        | Intent::SortByCost(..)
        | Intent::UsageModel(..)
        | Intent::MoreTasks
        | Intent::ShowCommand(..)
        | Intent::ShowActions(..) => view(intent, state),
        Intent::RetryMove => sources.retry_move(),
        Intent::CancelHomeMove(id) => sources.cancel_home_move(id),
        Intent::PromptTakeover => state.takeover = TakeoverPrompt::Confirm,
        Intent::CancelTakeover => state.takeover = TakeoverPrompt::Hidden,
        Intent::ConfirmTakeover => {
            state.takeover = TakeoverPrompt::Hidden;
            state.settings_error = sources.take_over(true).err();
        }
        Intent::PlannedTakeover(target) => {
            state.takeover = TakeoverPrompt::Hidden;
            sources.planned_takeover(target);
        }
        Intent::Device(name, action) => sources.device_action(name, action.clone()),
        Intent::EndConnection(address) => sources.end_connection(address),
        Intent::ProviderMode(provider, one_active) => {
            sources.set_provider_mode(provider, *one_active);
        }
        Intent::Refresh => sources.refresh_accounts(),
        Intent::CustomEndpoint(provider) => {
            state.custom_endpoint = !state.custom_endpoint || state.pi_provider != *provider;
            state.pi_provider = *provider;
            state.vault_notice = None;
        }
        Intent::ReviewHistory(export) => state.history_confirmation = Some(*export),
        Intent::DeleteHistory => {
            if state.history_confirmation.take() == Some(false) {
                sources.delete_history();
            }
        }
        Intent::ExportHistory => {
            if state.history_confirmation.take() == Some(true) {
                state.vault_notice = Some(sources.export_history().unwrap_or_else(|error| error));
            }
        }
        Intent::HeavyRun(command) => sources.run_heavy(command),
        Intent::HeavyStop => sources.stop_heavy(),
        Intent::CheckSecret(name) => {
            state.vault_notice = Some(
                sources
                    .check_secret(name)
                    .map_or_else(|error| error, |()| tr!("Secret check passed").into()),
            );
        }
        Intent::SignIn(op) => state.settings_error = sources.account_sign_in(op.clone()).err(),
        Intent::EditAccount(id, setting) => {
            state.account_edit = Some((id.clone(), *setting));
            state.settings_error = None;
        }
        Intent::CancelAccount => {
            state.account_edit = None;
            state.settings_error = None;
        }
        Intent::Account(id, change) => sources.change_account(id, *change),
        Intent::RunLimits(limits) => state.settings_error = sources.set_limits(limits).err(),
        Intent::RoutingMode(..)
        | Intent::Model(..)
        | Intent::Reasoning(..)
        | Intent::Summarize(..)
        | Intent::Reporting(..)
        | Intent::RevokeAlways(..)
        | Intent::ApproveReporting
        | Intent::DeclineReporting
        | Intent::StartFreeze
        | Intent::StopFreeze
        | Intent::ExportCorpus
        | Intent::EndAccess(..)
        | Intent::SetAction(..)
        | Intent::CheckIntegration(..)
        | Intent::RemoveIntegration(..)
        | Intent::CheckKeyring
        | Intent::Pause(..)
        | Intent::CyclePanel(..)
        | Intent::ResetPanels
        | Intent::MovePanel(..)
        | Intent::RemovePanel(..)
        | Intent::CopyRunbook(..)
        | Intent::ToggleRunbook(..)
        | Intent::Approve(..)
        | Intent::ApproveProposal
        | Intent::ApproveWording(..)
        | Intent::DismissProposal
        | Intent::CreateRule
        | Intent::PauseRule(..)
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
        Intent::WorkspaceSwitch(workspace) => {
            state.settings_error = sources.switch_workspace(workspace).err();
            state.tab = SettingsTab::Projects;
        }
        Intent::RemoveRepository(project, repository) => {
            state.settings_error = sources.remove_repository(*project, *repository).err();
        }
        Intent::SelectRepository(project, repository) => {
            sources.select_repository(*project, *repository);
        }
        Intent::CheckDrift(project) => {
            state.settings_error = sources.check_drift(*project).err();
        }
        Intent::DismissSuggestion {
            project,
            kind,
            subject,
        } => {
            sources.dismiss_suggestion(*project, kind, subject);
        }
        Intent::UndoPreference(receipt) => sources.undo_preference(receipt),
        Intent::PromotePreference(receipt) => sources.promote_preference(receipt),
        Intent::CheckProcess(name) => sources.check_process(name),
        Intent::RemoveProcess(name) => sources.remove_process(name),
        Intent::PromptFsevents => state.confirming_fsevents = true,
        Intent::CancelFsevents => state.confirming_fsevents = false,
        Intent::ConfirmFsevents => {
            state.confirming_fsevents = false;
            state.settings_error = sources.restart_fsevents(true).err();
        }
        Intent::Watch(key, index) => watch(sources, state, key, *index),
        Intent::PauseWatching => state.observe.paused = !state.observe.paused,
        Intent::MediaForm(kind) => {
            state.media_form = *kind;
        }
        Intent::ConfigureSearchService {
            name,
            endpoint,
            api_key,
        } => {
            let image_model = sources.models().image;
            state.settings_error = sources
                .configure_media_provider(
                    state
                        .media_form
                        .unwrap_or(orbist_protocol::MediaKind::Search),
                    name,
                    if state.media_form == Some(orbist_protocol::MediaKind::Image) {
                        &image_model
                    } else {
                        ""
                    },
                    endpoint,
                    api_key.as_deref(),
                )
                .err();
            if state.settings_error.is_none() {
                state.media_form = None;
            }
        }
        Intent::WithdrawMedia(kind) => {
            state.settings_error = sources.withdraw_media_provider(*kind).err();
        }
        Intent::Menu(_)
        | Intent::WorkspaceCreate
        | Intent::AddRepository(_)
        | Intent::MoveRepository(..)
        | Intent::SaveSpecPath(_)
        | Intent::SaveInstructions(_)
        | Intent::ApproveSuggestion { .. }
        | Intent::Login { .. }
        | Intent::SaveProjectDefaults(_)
        | Intent::AddProject
        | Intent::Close
        | Intent::SetCap(_)
        | Intent::RenameProject(_)
        | Intent::TagProject(_)
        | Intent::EditMcp(..)
        | Intent::SaveMcp
        | Intent::Policy(..)
        | Intent::RunMcp(..)
        | Intent::ConfirmMcp
        | Intent::NeedsAccount
        | Intent::Ask(_)
        | Intent::PreviewRule(_)
        | Intent::SaveRule(_)
        | Intent::TurnOn(_)
        | Intent::SaveAccount
        | Intent::ConnectEndpoint
        | Intent::CopySecret(_)
        | Intent::ReadCode(..)
        | Intent::EditLimit(..)
        | Intent::RenameDevice(..)
        | Intent::AddressDevice(..)
        | Intent::RunHeavy(..)
        | Intent::OpenSignInUrl(_)
        | Intent::CopySignIn(_)
        | Intent::CopyInvite(_)
        | Intent::ReviewConfiguration(..)
        | Intent::Configuration(..)
        | Intent::Update(_)
        | Intent::SaveSecret
        | Intent::SaveSearchService
        | Intent::General(_)
        | Intent::PromptPurge
        | Intent::ConfirmPurge
        | Intent::PromptReset
        | Intent::ConfirmReset
        | Intent::PromptRemoval(_)
        | Intent::ConfirmRemoval(_)
        | Intent::CancelDestructive
        | Intent::ToggleRecoveryGuide => {}
    }
    Effect::None
}
