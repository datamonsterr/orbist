use crate::card::{Fact, fact, mask};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Capture {
    #[default]
    Idle,
    Denied,
    Recording,
    Abandoned,
    Accepted,
}

impl Capture {
    #[must_use]
    pub const fn status(self) -> &'static str {
        match self {
            Self::Idle => "Not recording",
            Self::Denied => "Microphone access denied",
            Self::Recording => "Recording",
            Self::Abandoned => "Recording discarded",
            Self::Accepted => "Recording sent",
        }
    }

    pub fn start(&mut self, allowed: bool) {
        *self = if allowed {
            Self::Recording
        } else {
            Self::Denied
        };
    }

    pub fn abandon(&mut self) {
        if *self == Self::Recording {
            *self = Self::Abandoned;
        }
    }

    pub fn accept(&mut self) -> bool {
        let accepted = *self == Self::Recording;
        if accepted {
            *self = Self::Accepted;
        }
        accepted
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    pub goal: String,
    pub folder: String,
    pub repositories: Vec<String>,
    pub tags: Vec<String>,
}

impl Project {
    #[must_use]
    pub fn new(folder: &str, goal: &str, repositories: &[&str]) -> Self {
        let name = folder.rsplit('/').next().unwrap_or(folder).to_owned();
        Self {
            name,
            goal: goal.to_owned(),
            folder: folder.to_owned(),
            repositories: repositories.iter().map(|repo| (*repo).to_owned()).collect(),
            tags: Vec::new(),
        }
    }

    pub fn rename(&mut self, name: &str) {
        name.clone_into(&mut self.name);
    }

    pub fn tag(&mut self, tag: &str) {
        if !self.tags.iter().any(|known| known == tag) {
            self.tags.push(tag.to_owned());
        }
    }

    #[must_use]
    pub fn rows(&self) -> Vec<Fact> {
        let mut rows = vec![fact("Goal", &self.goal), fact("Folder", &self.folder)];
        for repository in &self.repositories {
            rows.push(fact("Git repository", repository));
            rows.push(fact("Delivery target", repository));
        }
        for tag in &self.tags {
            rows.push(fact("Tag", tag));
        }
        rows
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelState {
    Running,
    Paused,
    Stopped,
    Failed,
}

impl PanelState {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomPanel {
    pub name: String,
    pub built_in: bool,
    pub state: PanelState,
    pub log: Vec<String>,
    pub position: usize,
    pub hidden: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PanelHost {
    pub panels: Vec<CustomPanel>,
}

impl PanelHost {
    pub fn mount(&mut self, name: &str, built_in: bool) {
        let position = self.panels.len();
        self.panels.push(CustomPanel {
            name: name.to_owned(),
            built_in,
            state: PanelState::Running,
            log: vec!["mounted".to_owned()],
            position,
            hidden: false,
        });
    }

    fn panel(&mut self, name: &str) -> Option<&mut CustomPanel> {
        self.panels.iter_mut().find(|panel| panel.name == name)
    }

    pub fn set_state(&mut self, name: &str, state: PanelState) {
        if let Some(panel) = self.panel(name) {
            panel.state = state;
            panel.log.push(state.name().to_owned());
        }
    }

    pub fn hide(&mut self, name: &str, hidden: bool) {
        if let Some(panel) = self.panel(name) {
            panel.hidden = hidden;
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.panels
            .retain(|panel| panel.built_in || panel.name != name);
    }

    pub fn invoke(&mut self, name: &str, action: &str) -> bool {
        match self.panel(name) {
            Some(panel) if panel.state == PanelState::Running => {
                panel.log.push(format!("ran {action}"));
                true
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    CardAction,
    HostFiles,
    Network,
    PrivilegedCommand,
    Approve,
}

impl Capability {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::CardAction => "card action",
            Self::HostFiles => "host files",
            Self::Network => "network",
            Self::PrivilegedCommand => "privileged command",
            Self::Approve => "approval",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Sandbox {
    authorized: Vec<String>,
    pub ran: Vec<String>,
    pub blocked: Vec<Capability>,
}

impl Sandbox {
    #[must_use]
    pub fn new(authorized: &[&str]) -> Self {
        Self {
            authorized: authorized.iter().map(|name| (*name).to_owned()).collect(),
            ..Self::default()
        }
    }

    pub fn request(&mut self, capability: Capability, action: &str) -> bool {
        let allowed = capability == Capability::CardAction
            && self.authorized.iter().any(|known| known == action);
        if allowed {
            self.ran.push(action.to_owned());
        } else {
            self.blocked.push(capability);
        }
        allowed
    }

    #[must_use]
    pub fn notice(&self) -> Vec<String> {
        self.blocked
            .iter()
            .map(|capability| format!("Blocked: {}", capability.name()))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SharingState {
    #[default]
    Off,
    Previewing,
    On,
}

#[derive(Clone, Debug, Default)]
pub struct Sharing {
    pub state: SharingState,
    pub sent: u32,
}

impl Sharing {
    #[must_use]
    pub fn payload() -> Vec<Fact> {
        vec![
            fact("Payload", "app version, error kind, crash frames"),
            fact("Never included", "your work, paths or keys"),
            fact("Destination", "diagnostics.orbist.invalid"),
        ]
    }

    pub fn preview(&mut self) {
        self.state = SharingState::Previewing;
    }

    pub fn decline(&mut self) {
        self.state = SharingState::Off;
    }

    pub fn approve(&mut self) {
        if self.state == SharingState::Previewing {
            self.state = SharingState::On;
        }
    }

    pub fn disable(&mut self) {
        self.state = SharingState::Off;
    }

    pub fn send(&mut self) -> bool {
        let on = self.state == SharingState::On;
        if on {
            self.sent += 1;
        }
        on
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    Development,
    Alpha,
    Normal,
}

#[must_use]
pub fn build_kind(debug: bool, version: &str, alpha_feature: bool) -> Build {
    orbist_trace::skip!("Pure build channel classification from compile flags and version");
    if debug {
        Build::Development
    } else if alpha_feature || version.contains("-nightly") || version.contains("-alpha") {
        Build::Alpha
    } else {
        Build::Normal
    }
}

#[must_use]
pub fn current_build() -> Build {
    orbist_trace::skip!("Pure wrapper around compile-time build classification");
    build_kind(
        cfg!(debug_assertions),
        env!("CARGO_PKG_VERSION"),
        cfg!(feature = "alpha"),
    )
}

#[must_use]
pub fn observe_available(build: Build, saved_preference: bool) -> bool {
    saved_preference && build != Build::Normal
}

#[derive(Clone, Debug, Default)]
pub struct Observe {
    pub session: String,
    pub list_selection: usize,
    pub sequence: u64,
    pub detail: Vec<String>,
    pub paused: bool,
}

impl Observe {
    pub fn switch(&mut self, session: &str, index: usize) {
        session.clone_into(&mut self.session);
        self.list_selection = index;
        self.sequence = 0;
        self.detail.clear();
    }

    pub fn apply(&mut self, session: &str, sequence: u64, line: &str) -> bool {
        let fresh = !self.paused && session == self.session && sequence > self.sequence;
        if fresh {
            self.sequence = sequence;
            self.detail.push(mask(line));
        }
        fresh
    }

    #[must_use]
    pub fn status(&self) -> String {
        let live = if self.paused {
            "paused".to_owned()
        } else {
            format!("live at event {}", self.sequence)
        };
        format!("Watching {}, {live}", self.session)
    }
}

#[derive(Clone, Debug, Default)]
pub struct GlobalOverlay {
    pub supported: bool,
    pub registered: Option<String>,
    pub focused_app: String,
    pub previous: Option<String>,
}

impl GlobalOverlay {
    pub fn register(&mut self, keystroke: &str) -> bool {
        self.registered = self.supported.then(|| keystroke.to_owned());
        self.supported
    }

    pub fn summon(&mut self, keystroke: &str) -> bool {
        if self.registered.as_deref() != Some(keystroke) {
            return false;
        }
        self.previous = Some(std::mem::replace(
            &mut self.focused_app,
            "Orbist".to_owned(),
        ));
        true
    }

    pub fn dismiss(&mut self) {
        if let Some(app) = self.previous.take() {
            self.focused_app = app;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Download {
    Missing,
    Running(u8),
    Failed { at: u8, reason: String },
    Ready,
}

#[derive(Clone, Debug)]
pub struct Voice {
    pub download: Download,
    pub muted: bool,
    pub music: bool,
    pub volume: u8,
}

impl Voice {
    pub fn fail(&mut self, reason: &str) {
        if let Download::Running(at) = self.download {
            self.download = Download::Failed {
                at,
                reason: reason.to_owned(),
            };
        }
    }

    pub fn retry(&mut self) {
        if let Download::Failed { at, .. } = self.download {
            self.download = Download::Running(at);
        }
    }

    pub fn finish(&mut self) {
        self.download = Download::Ready;
    }

    #[must_use]
    pub fn chime(&self) -> u8 {
        orbist_trace::skip!("Notices use system audio independently of the speech model");
        if self.muted { 0 } else { self.volume }
    }

    #[must_use]
    pub fn notice(&self) -> String {
        orbist_trace::skip!("Static model progress labels contain no recording data");
        match &self.download {
            Download::Missing => "Whisper Tiny · 78 MB".to_owned(),
            Download::Running(at) => format!("Downloading voice model, {at}%"),
            Download::Failed { at, reason } => {
                format!("Voice model stopped at {at}%: {reason}")
            }
            Download::Ready => "Voice model ready".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Completion(String),
    Discovery(String),
    Incident(String),
    Risk(String),
    Permission(String),
}

#[derive(Clone, Debug, Default)]
pub struct Inbox {
    pub digest: Vec<String>,
    pub backlog: Vec<String>,
    pub urgent: Vec<Fact>,
}

impl Inbox {
    pub fn receive(&mut self, event: Event) {
        match event {
            Event::Completion(text) => self.digest.push(text),
            Event::Discovery(text) => self.backlog.push(text),
            Event::Incident(text) => self.urgent.push(fact("Production incident", &text)),
            Event::Risk(text) => self.urgent.push(fact("Irreversible risk", &text)),
            Event::Permission(text) => self.urgent.push(fact("Permission needed", &text)),
        }
    }

    #[must_use]
    pub fn announcement(&self) -> String {
        format!(
            "{} need you now, {} completed, {} in backlog",
            self.urgent.len(),
            self.digest.len(),
            self.backlog.len()
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Personal,
    Worker,
    Restricted,
}

impl Profile {
    pub const ALL: [Self; 3] = [Self::Personal, Self::Worker, Self::Restricted];

    #[must_use]
    pub const fn explain(self) -> (&'static str, &'static str) {
        match self {
            Self::Personal => (
                "Personal",
                "Your own computer: full access to your projects",
            ),
            Self::Worker => ("Worker", "Runs crewmates for chosen projects only"),
            Self::Restricted => ("Restricted", "No secrets and no network beyond the task"),
        }
    }
}

impl From<orbist_protocol::cloud::Profile> for Profile {
    fn from(profile: orbist_protocol::cloud::Profile) -> Self {
        orbist_trace::skip!("Pure enum conversion between protocol and desktop profile");
        match profile {
            orbist_protocol::cloud::Profile::Personal => Self::Personal,
            orbist_protocol::cloud::Profile::Worker => Self::Worker,
            orbist_protocol::cloud::Profile::Restricted => Self::Restricted,
        }
    }
}

impl From<Profile> for orbist_protocol::cloud::Profile {
    fn from(profile: Profile) -> Self {
        orbist_trace::skip!("Pure enum conversion between desktop and protocol profile");
        match profile {
            Profile::Personal => Self::Personal,
            Profile::Worker => Self::Worker,
            Profile::Restricted => Self::Restricted,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pairing {
    #[default]
    Discovered,
    Waiting,
    Paired,
    Revoked,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Enrollment {
    pub state: Pairing,
    pub chosen: Option<Profile>,
}

impl Enrollment {
    pub fn request(&mut self, profile: Profile) {
        self.chosen = Some(profile);
        self.state = Pairing::Waiting;
    }

    pub fn cancel(&mut self) {
        self.chosen = None;
        self.state = Pairing::Discovered;
    }

    pub fn authorize(&mut self) {
        if self.state == Pairing::Waiting {
            self.state = Pairing::Paired;
        }
    }

    pub fn revoke(&mut self) {
        if self.state == Pairing::Paired {
            self.state = Pairing::Revoked;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub name: String,
    pub value: String,
    pub source: String,
    pub host: String,
    pub revision: u32,
}

pub const SETTING_NAMES: [&str; 9] = [
    "Harness",
    "Account",
    "Credential",
    "Environment",
    "MCP",
    "Skill",
    "Version",
    "Permission",
    "Routing",
];

#[derive(Clone, Debug)]
pub struct Configuration {
    pub settings: Vec<Setting>,
}

impl Configuration {
    #[must_use]
    pub fn machine_default(host: &str) -> Self {
        let settings = SETTING_NAMES
            .iter()
            .map(|name| Setting {
                name: (*name).to_owned(),
                value: "default".to_owned(),
                source: "machine default".to_owned(),
                host: host.to_owned(),
                revision: 1,
            })
            .collect();
        Self { settings }
    }

    pub fn override_in_project(&mut self, name: &str, value: &str) {
        if let Some(setting) = self
            .settings
            .iter_mut()
            .find(|setting| setting.name == name)
        {
            setting.value = mask(value);
            "project override".clone_into(&mut setting.source);
            setting.revision += 1;
        }
    }

    #[must_use]
    pub fn rows(&self) -> Vec<Fact> {
        self.settings
            .iter()
            .map(|setting| {
                fact(
                    &setting.name,
                    &format!(
                        "{}, {}, on {}, revision {}",
                        setting.value, setting.source, setting.host, setting.revision
                    ),
                )
            })
            .collect()
    }
}

#[must_use]
pub fn group_accounts(signed_in: &[(&str, &str)]) -> Vec<Fact> {
    let mut rows: Vec<Fact> = Vec::new();
    for (account, machine) in signed_in {
        match rows.iter_mut().find(|row| row.label == *account) {
            Some(row) => {
                row.value.push_str(", ");
                row.value.push_str(machine);
            }
            None => rows.push(fact(account, machine)),
        }
    }
    rows
}

#[derive(Clone, Debug, Default)]
pub struct Feedback {
    corrections: Vec<String>,
    pub dismissed: bool,
}

impl Feedback {
    pub fn correct(&mut self, text: &str) {
        self.corrections.push(text.to_owned());
    }

    #[must_use]
    pub fn proposal(&self) -> Option<Vec<Fact>> {
        let latest = self.corrections.last()?;
        let count = self
            .corrections
            .iter()
            .filter(|text| *text == latest)
            .count();
        (count > 1 && !self.dismissed).then(|| {
            vec![
                fact("Proposed rule", latest),
                fact("Evidence", &format!("you corrected this {count} times")),
                fact("Scope", "this project"),
                fact("Approval", "needed before it applies"),
                fact("Undo", "remove it in Project knowledge"),
            ]
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Workload {
    Dedicated,
    Balanced,
    Background,
    Paused,
}

impl Workload {
    pub const ALL: [Self; 4] = [
        Self::Dedicated,
        Self::Balanced,
        Self::Background,
        Self::Paused,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dedicated => "Dedicated",
            Self::Balanced => "Balanced",
            Self::Background => "Background",
            Self::Paused => "Paused",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub recommended: Workload,
    pub chosen: Option<Workload>,
}

impl Placement {
    pub fn choose(&mut self, workload: Workload) {
        self.chosen = Some(workload);
    }

    pub fn recommend(&mut self, workload: Workload) {
        self.recommended = workload;
    }

    #[must_use]
    pub fn active(&self) -> Workload {
        self.chosen.unwrap_or(self.recommended)
    }

    #[must_use]
    pub fn order(&self) -> Vec<Workload> {
        let rest = Workload::ALL
            .into_iter()
            .filter(|workload| *workload != self.recommended);
        std::iter::once(self.recommended).chain(rest).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Constraint {
    Availability,
    Locality,
    Capability,
    Quota,
    Policy,
    Capacity,
}

impl Constraint {
    pub const ALL: [Self; 6] = [
        Self::Availability,
        Self::Locality,
        Self::Capability,
        Self::Quota,
        Self::Policy,
        Self::Capacity,
    ];

    #[must_use]
    pub const fn refusal(self) -> (&'static str, &'static str) {
        match self {
            Self::Availability => ("Studio", "offline: the computer is not reachable"),
            Self::Locality => ("Build host", "the project folder is not on that computer"),
            Self::Capability => ("Cursor", "cannot run the required tool"),
            Self::Quota => ("Claude", "allowance used up until it resets"),
            Self::Policy => ("Worker", "policy forbids this project there"),
            Self::Capacity => ("This computer", "all crew slots are busy"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    Percent(u16),
}

impl Scale {
    #[must_use]
    pub fn clamped(percent: u16) -> Self {
        Self::Percent(percent.clamp(80, 150))
    }

    #[must_use]
    pub fn factor(self) -> f32 {
        let Self::Percent(percent) = self;
        f32::from(percent) / 100.0
    }
}
