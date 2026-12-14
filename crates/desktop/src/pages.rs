use crate::card::{Fact, mask};
use crate::flows::{
    Constraint, Enrollment, Observe, Pairing, Profile, Project, Scale, Workload, observe_available,
};
use crate::model::Provider;
use crate::sources::{
    AUTONOMY, Appearance, DELIVERIES, PERIODS, ROUTING_MODES, SIZES, Server, SettingsSources,
    Spend, Visibility,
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
            Self::Models => Self::Intelligence,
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
    Mute,
    Music,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    Open(SettingsTab),
    Theme(usize),
    Size(u16),
    Toggle(Flag),
    Wash(i8),
    Volume(i8),
    AddProject,
    Delivery(usize, usize),
    Autonomy(usize, usize),
    Preset(Workload),
    Discover,
    Choose(Profile),
    Authorize,
    CancelPairing,
    Revoke,
    RetryMove,
    RoutingMode(usize),
    Period(u16),
    EndAccess(String),
    Pause(String, bool),
    ShowCommand(String),
    ShowActions(String),
    CyclePanel(String),
    ResetPanels,
    ToggleRunbook(String),
    ApproveProposal,
    DismissProposal,
    PauseAll,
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

    fn share(mut self, share: u8) -> Self {
        self.share = Some(share);
        self
    }

    fn steps(mut self, share: u8) -> Self {
        self.share = Some(share);
        self.stepped = true;
        self
    }

    fn alert(mut self) -> Self {
        self.alert = true;
        self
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
    Themes(usize),
    Readouts(Vec<(String, String)>),
    Days(Vec<Spend>),
    Shares(Vec<Spend>),
    Week(String, [bool; 7]),
    Hub(Vec<(String, String)>),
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

fn tiles(heading: &str, rows: Vec<Row>) -> Block {
    Block {
        heading: heading.to_owned(),
        tiles: true,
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
}

impl Default for PageState {
    fn default() -> Self {
        Self {
            tab: SettingsTab::General,
            period: 30,
            shown_command: None,
            shown_actions: None,
            observe: Observe::default(),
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
            let line = turn.lines.join("; ");
            state.observe.apply(key, sequence, &line);
        }
    }
}

pub fn apply(intent: &Intent, sources: &dyn SettingsSources, state: &mut PageState) -> Effect {
    match intent {
        Intent::Open(tab) => state.tab = *tab,
        Intent::Theme(theme) => change(sources, |appearance| appearance.theme = *theme),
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
        Intent::Delivery(project, delivery) => sources.set_delivery(*project, *delivery),
        Intent::Autonomy(project, autonomy) => sources.set_autonomy(*project, *autonomy),
        Intent::Preset(preset) => sources.set_preset(*preset),
        Intent::Discover => sources.set_enrollment(Some(Enrollment::default())),
        Intent::Choose(profile) => pairing(sources, |enrollment| enrollment.request(*profile)),
        Intent::Authorize => pairing(sources, Enrollment::authorize),
        Intent::CancelPairing => pairing(sources, Enrollment::cancel),
        Intent::Revoke => pairing(sources, Enrollment::revoke),
        Intent::RetryMove => sources.retry_move(),
        Intent::RoutingMode(mode) => sources.set_routing_mode(*mode),
        Intent::Period(days) => state.period = *days,
        Intent::EndAccess(name) => sources.end_access(name),
        Intent::Pause(name, paused) => sources.set_paused(name, *paused),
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
        Intent::CyclePanel(name) => sources.cycle_panel(name),
        Intent::ResetPanels => sources.reset_panels(),
        Intent::ToggleRunbook(name) => sources.toggle_runbook(name),
        Intent::ApproveProposal => sources.approve_proposal(),
        Intent::DismissProposal => sources.dismiss_proposal(),
        Intent::PauseAll => sources.pause_all(),
        Intent::Approve(rule, declared) => {
            let _exact = sources.approve(*rule, declared);
        }
        Intent::Watch(key, index) => watch(sources, state, key, *index),
        Intent::PauseWatching => state.observe.paused = !state.observe.paused,
        Intent::AddProject => {}
    }
    Effect::None
}

#[must_use]
pub fn build(sources: &dyn SettingsSources, state: &PageState) -> Option<Page> {
    Some(match state.tab {
        SettingsTab::General | SettingsTab::Keyboard => return None,
        SettingsTab::Appearance => appearance(sources),
        SettingsTab::Panels => panels(sources),
        SettingsTab::Projects => projects(sources),
        SettingsTab::ProjectPage(index) => project_page(sources, index)?,
        SettingsTab::Intelligence => intelligence(sources),
        SettingsTab::Models => models(sources),
        SettingsTab::Usage => usage(sources, state.period),
        SettingsTab::Runbooks => runbooks(sources),
        SettingsTab::Automation => automation(sources),
        SettingsTab::AutomationRule(index) => rule(sources, index)?,
        SettingsTab::Integrations => integrations(sources, state),
        SettingsTab::Secrets => secrets(sources),
        SettingsTab::Devices => devices(sources),
        SettingsTab::Observe => {
            if !observe_shown(sources) {
                return None;
            }
            observe(sources, state)
        }
    })
}

fn choice<T: Copy + PartialEq>(
    values: &[T],
    name: impl Fn(T) -> String,
    intent: impl Fn(T) -> Intent,
    picked: T,
) -> Control {
    Control::Choice(
        values
            .iter()
            .map(|value| (name(*value), intent(*value)))
            .collect(),
        values
            .iter()
            .position(|value| *value == picked)
            .unwrap_or(0),
    )
}

fn named(names: &[&str], intent: impl Fn(usize) -> Intent, picked: usize) -> Control {
    Control::Choice(
        names
            .iter()
            .enumerate()
            .map(|(index, name)| ((*name).to_owned(), intent(index)))
            .collect(),
        picked,
    )
}

fn stepper(row: Row, intent: fn(i8) -> Intent) -> Row {
    row.button("Less", intent(-10)).button("More", intent(10))
}

fn appearance(sources: &dyn SettingsSources) -> Page {
    let now = sources.appearance();
    let voice = sources.voice();
    let switch = |icon, label: &str, on, flag| {
        Row::new(icon, label, "").control(Control::Switch(on, Intent::Toggle(flag)))
    };
    page(
        "Appearance",
        "How Orbist looks and sounds on this computer.",
        vec![
            drawn("Theme", Figure::Themes(now.theme)),
            list(
                "Look",
                vec![
                    Row::new("doc", "Language", now.language).hint("No translations exist yet"),
                    Row::new("usage", "Size", "").control(choice(
                        &SIZES,
                        |size| format!("{size}%"),
                        Intent::Size,
                        now.scale,
                    )),
                    switch(
                        "activity",
                        "Reduce motion",
                        now.reduced_motion,
                        Flag::ReducedMotion,
                    ),
                    stepper(
                        Row::new("monitor", "Translucency", format!("{}%", now.wash))
                            .steps(now.wash),
                        Intent::Wash,
                    ),
                ],
            ),
            list(
                "Audio",
                vec![
                    stepper(
                        Row::new("mic", "Volume", format!("{}%", now.volume)).steps(now.volume),
                        Intent::Volume,
                    ),
                    Row::new("mic", "Voice model", voice.notice()),
                    switch("mic", "Mute", voice.muted, Flag::Mute),
                    switch("mic", "Music", voice.music, Flag::Music),
                ],
            ),
            list(
                "Voices and notices",
                vec![
                    switch(
                        "crew",
                        "Model names on crewmates",
                        now.crew_model_names,
                        Flag::CrewModelNames,
                    ),
                    switch(
                        "board",
                        "Cards side by side",
                        now.side_by_side,
                        Flag::SideBySide,
                    ),
                    switch(
                        "doc",
                        "Keep cards maximized",
                        now.keep_maximized,
                        Flag::KeepMaximized,
                    ),
                    switch(
                        "clock",
                        "Pause voices when away",
                        now.pause_when_away,
                        Flag::PauseWhenAway,
                    ),
                    switch("alert", "Notice sound", now.notice_sound, Flag::NoticeSound),
                ],
            ),
        ],
    )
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

fn repositories(count: usize) -> String {
    match count {
        0 => "no repository".to_owned(),
        1 => "1 repository".to_owned(),
        many => format!("{many} repositories"),
    }
}

fn projects(sources: &dyn SettingsSources) -> Page {
    let rows = sources
        .projects()
        .into_iter()
        .enumerate()
        .map(|(index, settings)| {
            let project: Project = settings.project;
            Row::new(
                "folder",
                &project.name,
                repositories(project.repositories.len()),
            )
            .hint(format!(
                "{} waiting · {} working",
                settings.waiting, settings.working
            ))
            .button("Open", Intent::Open(SettingsTab::ProjectPage(index)))
        })
        .collect();
    page(
        "Projects",
        "A folder and a goal. Git settings appear only for repositories.",
        vec![
            list("Your projects", rows),
            list(
                "Add",
                vec![
                    Row::new("folder", "New project", "").button("Add project", Intent::AddProject),
                ],
            ),
        ],
    )
}

fn facts(icon: &'static str, rows: Vec<Fact>) -> Vec<Row> {
    rows.into_iter()
        .map(|fact| Row::new(icon, fact.label, fact.value))
        .collect()
}

fn project_page(sources: &dyn SettingsSources, index: usize) -> Option<Page> {
    let settings = sources.projects().into_iter().nth(index)?;
    let mut how = vec![
        Row::new("doc", "Instructions", &settings.instructions),
        Row::new("doc", "Specification", &settings.spec),
        Row::new("crew", "Autonomy", "").control(named(
            &AUTONOMY,
            |value| Intent::Autonomy(index, value),
            settings.autonomy,
        )),
        Row::new("usage", "Priority", &settings.priority),
    ];
    if !settings.project.repositories.is_empty() {
        how.push(Row::new("branch", "Delivery", "").control(named(
            &DELIVERIES,
            |value| Intent::Delivery(index, value),
            settings.delivery,
        )));
    }
    Some(page(
        settings.project.name.clone(),
        "This project's page.",
        vec![
            list("Project", facts("folder", settings.project.rows())),
            list("How the crew works", how),
            list(
                "Back",
                vec![
                    Row::new("folder", "All projects", "")
                        .button("Back", Intent::Open(SettingsTab::Projects)),
                ],
            ),
        ],
    ))
}

fn intelligence(sources: &dyn SettingsSources) -> Page {
    let rows = sources
        .accounts()
        .into_iter()
        .map(|account| {
            let reset = account.reset.map_or_else(
                || "no reset".to_owned(),
                |reset| format!("resets in {reset}"),
            );
            let mut row = Row::new(
                "intelligence",
                format!("{} · {}", account.provider, account.name),
                account.machines.join(", "),
            )
            .hint(format!(
                "{}, {}% used, {}% expected by now, {reset}",
                account.plan, account.used, account.expected
            ))
            .share(account.used);
            row.tick = Some(account.expected);
            row.pod = Provider::ALL
                .into_iter()
                .find(|provider| provider.name() == account.provider);
            row
        })
        .collect();
    page(
        "Intelligence",
        "One row for each account, on every computer that is signed in.",
        vec![
            list("Accounts", rows),
            list(
                "Routing",
                vec![
                    Row::new("knowledge", "Models and routing", "")
                        .button("Open", Intent::Open(SettingsTab::Models)),
                ],
            ),
        ],
    )
}

fn models(sources: &dyn SettingsSources) -> Page {
    let board = sources.models();
    let levels = board
        .levels
        .into_iter()
        .zip(Provider::ALL)
        .map(|(level, provider)| {
            let mut row = Row::new(
                "intelligence",
                level.name,
                format!("{}, then {}", level.preferred, level.fallback),
            )
            .hint(format!("{} reasoning", level.reasoning));
            row.pod = Some(provider);
            row
        })
        .collect();
    let route = board
        .route
        .into_iter()
        .map(|(label, value)| Row::new("knowledge", label, value))
        .collect();
    page(
        "Models and routing",
        "Which model takes each level of work, and why.",
        vec![
            tiles("Levels", levels),
            list(
                "Routing",
                vec![
                    Row::new("knowledge", "Routing mode", "").control(named(
                        &ROUTING_MODES,
                        Intent::RoutingMode,
                        board.routing_mode,
                    )),
                    Row::new("usage", "Ask above", board.ask_above),
                ],
            ),
            list("The latest route", route),
        ],
    )
}

fn bars(icon: &'static str, spends: Vec<Spend>) -> Vec<Row> {
    spends
        .into_iter()
        .map(|spend| Row::new(icon, spend.label, spend.amount).share(spend.share))
        .collect()
}

fn usage(sources: &dyn SettingsSources, period: u16) -> Page {
    let board = sources.usage(period);
    let warnings = board
        .shortages
        .into_iter()
        .flat_map(|shortage| {
            let resets = shortage.resets.unwrap_or_else(|| "time unknown".to_owned());
            [
                Row::new("alert", "Affected", shortage.affected).alert(),
                Row::new("alert", "Shortfall", shortage.shortfall).alert(),
                Row::new("clock", "Resets", resets).alert(),
                Row::new("intelligence", "Remedy", shortage.remedy).alert(),
            ]
        })
        .collect();
    page(
        "Usage",
        "What the work cost. Estimates are marked.",
        vec![
            list(
                "Range",
                vec![Row::new("clock", "Period", "").control(choice(
                    &PERIODS,
                    |days| format!("{days} days"),
                    Intent::Period,
                    period,
                ))],
            ),
            list("Running low", warnings),
            drawn(
                "Totals",
                Figure::Readouts(vec![
                    ("Spent".to_owned(), board.total),
                    ("Tokens".to_owned(), board.tokens),
                    ("Tasks".to_owned(), board.tasks),
                ]),
            ),
            drawn("Each day", Figure::Days(board.days)),
            drawn("Where it went", Figure::Shares(board.work)),
            list("By model", bars("intelligence", board.models)),
            list("Recent tasks", bars("board", board.recent)),
        ],
    )
}

fn runbooks(sources: &dyn SettingsSources) -> Page {
    let shelf = |yours: bool| {
        sources
            .runbooks()
            .into_iter()
            .filter(|runbook| runbook.yours == yours)
            .map(|runbook| {
                Row::new("doc", &runbook.name, "")
                    .hint(&runbook.hint)
                    .control(Control::Switch(
                        runbook.on,
                        Intent::ToggleRunbook(runbook.name.clone()),
                    ))
            })
            .collect()
    };
    let mut proposal = facts("intelligence", sources.proposal().unwrap_or_default());
    if let Some(row) = proposal.iter_mut().find(|row| row.label == "Approval") {
        *row = row
            .clone()
            .button("Approve", Intent::ApproveProposal)
            .button("Dismiss", Intent::DismissProposal);
    }
    let mut yours: Vec<Row> = shelf(true);
    let mut own =
        Row::new("plus", "Make your own", "").hint("Tell the first mate what to remember");
    own.dashed = true;
    yours.push(own);
    page(
        "Runbooks",
        "Plain instructions the crew follows.",
        vec![
            list("Remember this?", proposal),
            tiles("Built in", shelf(false)),
            tiles("Yours", yours),
        ],
    )
}

fn automation(sources: &dyn SettingsSources) -> Page {
    let rows = sources
        .rules()
        .into_iter()
        .enumerate()
        .map(|(index, rule)| {
            Row::new(
                "clock",
                &rule.name,
                format!("{}, {}, {}", rule.project, rule.next_run, rule.state()),
            )
            .button("Open", Intent::Open(SettingsTab::AutomationRule(index)))
        })
        .collect();
    page(
        "Automation",
        "Rules run only with the exact text you approved.",
        vec![
            list("Rules", rows),
            list(
                "All",
                vec![Row::new("alert", "Every rule", "").button("Pause all", Intent::PauseAll)],
            ),
        ],
    )
}

pub const WEEK: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn rule(sources: &dyn SettingsSources, index: usize) -> Option<Page> {
    let rule = sources.rules().into_iter().nth(index)?;
    let declared = rule.declared();
    let state = rule.state();
    let mut approval = Row::new("check", "State", state);
    if state != "On" {
        approval = approval.button(
            "Approve this text",
            Intent::Approve(index, declared.clone()),
        );
    }
    let (every, time) = rule
        .when
        .split_once(" at ")
        .unwrap_or((rule.when.as_str(), ""));
    let days = WEEK.map(|day| every == "every day" || every.ends_with(day));
    let time = time.to_owned();
    Some(page(
        rule.name.clone(),
        "Read the whole sentence before you approve it.",
        vec![
            list(
                "Setup",
                vec![
                    Row::new("clock", "When", rule.when.clone()),
                    Row::new("intelligence", "What happens", rule.what.clone()),
                    Row::new("check", "Only if", rule.only_if.clone()),
                ],
            ),
            drawn("Next 7 days", Figure::Week(time, days)),
            list(
                "Approval",
                vec![Row::new("doc", "Exact text", declared), approval],
            ),
            list(
                "Back",
                vec![
                    Row::new("clock", "All rules", "")
                        .button("Back", Intent::Open(SettingsTab::Automation)),
                ],
            ),
        ],
    ))
}

fn integrations(sources: &dyn SettingsSources, state: &PageState) -> Page {
    let mut rows = Vec::new();
    for integration in sources.integrations() {
        let name = integration.name.clone();
        let (value, command) = match integration.server {
            Server::Service => (
                integration.signed_in.map_or_else(
                    || "not signed in".to_owned(),
                    |user| format!("signed in as {user}"),
                ),
                None,
            ),
            Server::Coordinator { command, host } => (
                format!("program the coordinator runs on {host}"),
                Some(command),
            ),
            Server::Addressed { url } => (format!("server at {url}"), None),
            Server::Unknown => (String::new(), None),
        };
        let allowed = integration
            .actions
            .iter()
            .filter(|(_, always)| *always)
            .count();
        let health = if integration.healthy {
            "healthy"
        } else {
            "failing"
        };
        let mut row = Row::new("knowledge", &name, value)
            .hint(format!(
                "{health}, {allowed} of {} actions always allowed",
                integration.actions.len()
            ))
            .control(Control::Switch(
                !integration.paused,
                Intent::Pause(name.clone(), !integration.paused),
            ));
        row.health = Some(integration.healthy && !integration.paused);
        if command.is_some() {
            row = row.button("Show command", Intent::ShowCommand(name.clone()));
        }
        if !integration.actions.is_empty() {
            row = row.button("Actions", Intent::ShowActions(name.clone()));
        }
        rows.push(row);
        if state.shown_actions.as_ref() == Some(&name) {
            rows.extend(integration.actions.iter().map(|(action, always)| {
                let allowed = if *always {
                    "always allowed"
                } else {
                    "asks first"
                };
                Row::new("check", action, allowed)
            }));
        }
        if let Some(command) = command.filter(|_| state.shown_command.as_ref() == Some(&name)) {
            rows.push(Row::new("doc", "Command", mask(&command)));
        }
    }
    page(
        "Integrations",
        "Services and tools the crew can reach.",
        vec![list("Connected", rows)],
    )
}

fn secrets(sources: &dyn SettingsSources) -> Page {
    let board = sources.secrets();
    let rows = board
        .secrets
        .into_iter()
        .map(|secret| {
            let used = secret.use_note != "not in use";
            let mut row = Row::new("doc", &secret.name, secret.use_note);
            if secret.protected {
                row = row.hint("Protected: asks every time");
            }
            if used {
                row = row.button("End access", Intent::EndAccess(secret.name));
            }
            row
        })
        .collect();
    let sites = board
        .sites
        .into_iter()
        .map(|(site, logins)| Row::new("globe", site, format!("{logins} logins")))
        .collect();
    page(
        "Secrets",
        "Values never appear here, only names and who may use them.",
        vec![
            list("Vault", vec![Row::new("check", "Keyring", board.keyring)]),
            list("Secrets", rows),
            list("Browser sign-ins", sites),
        ],
    )
}

fn enrollment(current: Option<Enrollment>) -> Vec<Row> {
    let Some(enrollment) = current else {
        return vec![
            Row::new("monitor", "Add a computer", "").button("Discover", Intent::Discover),
        ];
    };
    let chosen = enrollment.chosen.map(|profile| profile.explain().0);
    match enrollment.state {
        Pairing::Discovered => Profile::ALL
            .into_iter()
            .map(|profile| {
                let (name, text) = profile.explain();
                Row::new("monitor", name, text).button("Choose", Intent::Choose(profile))
            })
            .collect(),
        Pairing::Waiting => vec![
            Row::new("clock", "Pairing", "waiting for the other computer")
                .button("Authorize", Intent::Authorize)
                .button("Cancel", Intent::CancelPairing),
            Row::new("clock", "Code expires", "in 4m 30s"),
        ],
        Pairing::Paired => vec![
            Row::new(
                "check",
                "Pairing",
                format!("paired as {}", chosen.unwrap_or("Worker")),
            )
            .button("Revoke", Intent::Revoke),
        ],
        Pairing::Revoked => vec![
            Row::new("alert", "Pairing", "access revoked")
                .button("Discover again", Intent::Discover),
        ],
    }
}

fn devices(sources: &dyn SettingsSources) -> Page {
    let board = sources.devices();
    let nodes = board
        .devices
        .iter()
        .map(|device| (device.name.clone(), device.status.clone()))
        .collect();
    let machines = board
        .devices
        .into_iter()
        .map(|device| {
            let accounts = if device.accounts.is_empty() {
                "no accounts".to_owned()
            } else {
                device.accounts.join(", ")
            };
            Row::new("monitor", device.name, device.role).hint(format!(
                "{} · {} · {accounts}",
                device.address, device.status
            ))
        })
        .collect();
    let moving = board
        .moving
        .into_iter()
        .map(|(to, progress)| {
            let label = format!("Move to {to}");
            if progress >= 100 {
                Row::new("check", label, "arrived")
            } else {
                Row::new(
                    "alert",
                    label,
                    format!("sending files, {progress}%, stalled"),
                )
                .share(progress)
                .alert()
                .button("Retry the move", Intent::RetryMove)
            }
        })
        .collect();
    let standby = board.standby;
    let mut ready = vec![
        Row::new("check", "Active", standby.active),
        Row::new("clock", "Last checkpoint", standby.checkpoint),
    ];
    for (label, value) in [
        ("Standby gap", standby.gap),
        ("Witness", standby.witness),
        ("Election", standby.election),
        ("Remedy", standby.remedy),
    ] {
        ready.extend(value.map(|value| Row::new("alert", label, value)));
    }
    let placement = board.placement;
    let workloads = placement.order();
    let limits = vec![
        Row::new("activity", "Workload", "")
            .hint(format!("{} is recommended", placement.recommended.name()))
            .control(choice(
                &workloads,
                |workload| workload.name().to_owned(),
                Intent::Preset,
                placement.active(),
            )),
        Row::new("crew", "Access profile", "Worker, set separately"),
        Row::new("general", "Advanced", "CPU, memory and crew slots"),
    ];
    let refusals = board
        .refusals
        .into_iter()
        .map(Constraint::refusal)
        .map(|(route, reason)| Row::new("alert", route, reason))
        .collect();
    page(
        "Devices",
        "Where the first mate lives and where the crew may work.",
        vec![
            drawn("Topology", Figure::Hub(nodes)),
            tiles("Computers", machines),
            list("Add", enrollment(board.enrollment)),
            list("Move", moving),
            list("Standby", ready),
            list("How much work this computer takes", limits),
            list("Why work is not placed", refusals),
            list(
                "Settings in effect",
                facts("general", board.configuration.rows()),
            ),
        ],
    )
}

fn observe(sources: &dyn SettingsSources, state: &PageState) -> Page {
    let watched = &state.observe;
    let sessions = sources
        .traces()
        .into_iter()
        .enumerate()
        .map(|(index, trace)| {
            let mut row = Row::new("activity", format!("Session {}", trace.key), "");
            row.hint = trace.agent;
            row.open = Some(Intent::Watch(trace.key, index));
            row
        })
        .collect();
    let mut detail = Vec::new();
    if !watched.session.is_empty() {
        let name = if watched.paused { "Resume" } else { "Pause" };
        detail.push(
            Row::new("activity", "Status", watched.status()).button(name, Intent::PauseWatching),
        );
        detail.extend(
            watched
                .detail
                .iter()
                .enumerate()
                .map(|(index, line)| Row::new("doc", format!("Turn {}", index + 1), line)),
        );
    }
    let mut shown = page(
        "Observe",
        "Developer builds only: what each session was told and answered.",
        vec![list("Sessions", sessions), list("Detail", detail)],
    );
    shown.split = shown.blocks.len() == 2;
    shown
}
