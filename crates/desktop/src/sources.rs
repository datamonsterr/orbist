use crate::card::Fact;
use crate::flows::{Build, Configuration, Enrollment, Placement, Project, Voice, Workload};

pub const THEMES: [&str; 6] = [
    "Dark",
    "Light",
    "Tokyo Night",
    "Dracula",
    "Catppuccin Mocha",
    "System",
];
pub const SIZES: [u16; 6] = [80, 90, 100, 110, 125, 150];

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Appearance {
    pub theme: usize,
    pub language: String,
    pub scale: u16,
    pub reduced_motion: bool,
    pub wash: u8,
    pub volume: u8,
    pub crew_model_names: bool,
    pub side_by_side: bool,
    pub keep_maximized: bool,
    pub pause_when_away: bool,
    pub notice_sound: bool,
    pub card_size: usize,
    pub group_crew: bool,
    pub app_font: usize,
    pub reading_font: usize,
    pub code_font: usize,
    pub style: usize,
}

pub const CARD_SIZES: [&str; 4] = ["Usual", "Wide", "Full", "Maximized"];
pub const APP_FONTS: [&str; 2] = ["Space Grotesk", "System"];
pub const READING_FONTS: [&str; 3] = ["Same as the app font", "Source Serif", "System"];
pub const CODE_FONTS: [&str; 3] = ["JetBrains Mono", "Fira Code", "System mono"];
pub const STYLES: [&str; 3] = ["Orbist", "Deep field", "Rain"];

pub trait AppearanceSource {
    fn appearance(&self) -> Appearance;
    fn set_appearance(&self, appearance: Appearance);
    fn voice(&self) -> Voice;
    fn set_voice(&self, voice: Voice);
}

pub const DELIVERIES: [&str; 3] = ["As a pull request", "Local merge", "Batched pull request"];
pub const RIGOR: [&str; 3] = ["Quick", "Default", "Careful"];
pub const COST_LIMITS: [&str; 3] = ["Follow app", "Own amount", "No limit"];
pub const AUTONOMY: [&str; 3] = ["Ask first", "Follow app", "Run on its own"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceInfo {
    pub name: String,
    pub projects: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSuggestion {
    pub project: u64,
    pub kind: String,
    pub subject: String,
    pub evidence: String,
    pub scope: String,
    pub receipt: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivePreference {
    pub receipt: String,
    pub text: String,
    pub personal: bool,
    pub project: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectSettings {
    pub project: Project,
    pub instructions: String,
    pub shared_instructions: String,
    pub private_instructions: String,
    pub spec: String,
    pub delivery: usize,
    pub autonomy: usize,
    pub priority: String,
    pub waiting: u8,
    pub working: u8,
    pub rigor: usize,
    pub appearance: [u8; 2],
    pub cost_limit: usize,
    pub cap: Option<u64>,
    pub grants: Vec<String>,
    pub batch: Vec<String>,
    pub id: u64,
    pub accounts: u8,
    pub remote: String,
    pub working_branch: String,
    pub default_branch: String,
    pub selected_repository: usize,
    pub tag_notes: Vec<(String, String)>,
    pub ask_before_tools: bool,
}

impl ProjectSettings {
    #[must_use]
    pub fn tag_note(&self, tag: &str) -> &str {
        self.tag_notes
            .iter()
            .find(|(name, _)| name == tag)
            .map_or("", |(_, note)| note)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectChange {
    Rename(String),
    Tag(String),
    Rigor(usize),
    CostLimit(usize),
    Priority(String),
    SpecPath(String),
    AskBeforeTools(bool),
    Cap(u64),
    Grant(String, bool),
    Remove,
}

pub trait ProjectSource {
    fn projects(&self) -> Vec<ProjectSettings>;
    fn add_project(&self, folder: &str, goal: &str) -> Result<(), String>;
    fn set_project_appearance(&self, project: usize, pair: [u8; 2]);
    fn set_delivery(&self, project: usize, delivery: usize);
    fn set_autonomy(&self, project: usize, autonomy: usize);
    fn change_project(&self, project: usize, change: &ProjectChange);
    fn projects_home(&self) -> String;
    fn set_projects_home(&self, path: &str) -> Result<(), String>;
    fn task_key(&self) -> String;
    fn set_task_key(&self, key: &str);

    fn workspaces(&self) -> Vec<WorkspaceInfo> {
        orbist_trace::skip!("Default single workspace for sources without workspace storage");
        vec![WorkspaceInfo {
            name: "default".to_owned(),
            projects: self.projects().len(),
        }]
    }

    fn active_workspace(&self) -> String {
        orbist_trace::skip!("Default active workspace name");
        "default".to_owned()
    }

    fn create_workspace(&self, _name: &str) -> Result<(), String> {
        orbist_trace::skip!("Fixture sources cannot create workspaces");
        Ok(())
    }

    fn switch_workspace(&self, _name: &str) -> Result<(), String> {
        orbist_trace::skip!("Fixture sources cannot switch workspaces");
        Ok(())
    }

    fn add_repository(&self, _project: usize, _folder: &str) -> Result<(), String> {
        orbist_trace::skip!("Fixture sources cannot add repositories");
        Ok(())
    }

    fn remove_repository(&self, _project: usize, _repository: usize) -> Result<(), String> {
        orbist_trace::skip!("Fixture sources cannot remove repositories");
        Ok(())
    }

    fn move_repository(
        &self,
        _project: usize,
        _repository: usize,
        _destination: &str,
    ) -> Result<(), String> {
        orbist_trace::skip!("Fixture sources cannot move repositories");
        Ok(())
    }

    fn select_repository(&self, _project: usize, _repository: usize) {
        orbist_trace::skip!("Fixture sources do not switch project repositories");
    }

    fn save_instructions(
        &self,
        _project: usize,
        _shared: &str,
        _private: &str,
    ) -> Result<(), String> {
        orbist_trace::skip!("Fixture sources cannot save instructions");
        Ok(())
    }

    fn check_drift(&self, _project: usize) -> Result<(), String> {
        orbist_trace::skip!("Fixture sources cannot check spec drift");
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub node: Option<orbist_protocol::NodeKey>,
    pub name: String,
    pub role: String,
    pub address: String,
    pub status: String,
    pub accounts: Vec<String>,
    pub phone: bool,
    pub restricted: bool,
    pub progress: Option<u8>,
    pub control_unavailable: Option<String>,
    pub route: Option<String>,
    pub last_contact_ms: Option<u64>,
    pub desired_revision: Option<String>,
    pub applied_revision: Option<String>,
    pub drift: bool,
    pub last_verified_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mate {
    pub name: String,
    pub computer: String,
    pub here: bool,
    pub action: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceAction {
    PhoneAuthority(bool),
    Update,
    Restart,
    Rename(String),
    ChangeAddress(String),
    MoveHome,
    AppointStandby,
    AppointWitness,
    Remove,
}

#[derive(Clone, Debug)]
pub struct Standby {
    pub handoff: Option<String>,
    pub can_take_over: bool,
    pub active: String,
    pub checkpoint: String,
    pub gap: Option<String>,
    pub witness: Option<String>,
    pub election: Option<String>,
    pub remedy: Option<String>,
    pub successor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TailscaleState {
    Joined(String),
    Unused(String),
    SignedOut,
    Missing,
    Unreadable,
    Pending,
}

pub type MachineRow = (
    Option<String>,
    String,
    orbist_engine::desktop::machine::Policy,
    orbist_engine::execution::Preset,
);

#[derive(Clone, Debug)]
pub struct DeviceBoard {
    pub policies: Vec<MachineRow>,
    pub devices: Vec<Device>,
    pub standby: Standby,
    pub placement: Placement,
    pub configuration: Configuration,
    pub enrollment: Option<Enrollment>,
    pub moving: Option<(String, u8)>,
    pub refusals: Vec<(String, String)>,
    pub home_move: Option<orbist_protocol::fleet::HomeMoveView>,
    pub mates: Vec<Mate>,
    pub update: Option<(String, String)>,
    pub connections: Vec<(String, String)>,
    pub tailscale: TailscaleState,
    pub requests: Vec<orbist_protocol::DesktopRequest>,
    pub invite: Option<PhoneInvite>,
    pub discovered: Vec<orbist_protocol::fleet::DiscoveredDevice>,
    pub pairing: Option<orbist_protocol::fleet::PairingView>,
    pub configurations: Vec<orbist_protocol::fleet::MachineConfigurationView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneInvite {
    pub link: String,
    pub minutes_left: Option<u64>,
}

pub type DeviceReply = std::sync::mpsc::Receiver<Result<orbist_protocol::LocalReply, String>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeavyGate {
    pub computer: String,
    pub busy: Option<String>,
    pub load: String,
    pub running: Option<(String, u64)>,
    pub last: Option<String>,
    pub notice: Option<String>,
}

pub trait DeviceSource {
    fn heavy_gate(&self) -> Option<HeavyGate> {
        orbist_trace::skip!("Fixtures and remote views have no local service");
        None
    }
    fn run_heavy(&self, _command: &str) {
        orbist_trace::skip!("Fixtures and remote views have no local service");
    }
    fn stop_heavy(&self) {
        orbist_trace::skip!("Fixtures and remote views have no local service");
    }
    fn device_request(&self, _request: orbist_protocol::LocalRequest) -> Option<DeviceReply> {
        orbist_trace::skip!("Fixture devices have no authenticated service");
        None
    }
    fn set_limit(&self, _node: Option<String>, _key: &str, _value: &str) -> Result<(), String> {
        orbist_trace::skip!("Only live devices support coordinator policy edits");
        Err("No local service".into())
    }
    fn local_configuration(&self) -> Option<crate::configuration::Local> {
        orbist_trace::skip!("Fixtures and non-local views have no coordinator filesystem");
        None
    }
    fn browser_fixture(&self) -> bool {
        orbist_trace::skip!("Only fixtures show sample browser content");
        true
    }
    fn browser(
        &self,
        _task: &str,
        _action: orbist_protocol::local::BrowserAction,
    ) -> Option<Result<orbist_protocol::local::BrowserFrame, String>> {
        orbist_trace::skip!("Fixture workspaces use the reference page");
        None
    }
    fn fleet(&self) -> orbist_protocol::fleet::View;
    fn fleet_action(&self, action: &orbist_protocol::fleet::Action) -> Result<(), String>;
    fn cloud(&self) -> Option<orbist_protocol::cloud::CloudView>;
    fn cloud_request(
        &self,
        request: orbist_protocol::LocalRequest,
    ) -> Result<orbist_protocol::LocalReply, String>;
    fn cloud_details(&self) -> crate::cloud::Details {
        crate::cloud::Details::default()
    }
    fn devices(&self) -> DeviceBoard;
    fn set_preset(&self, preset: Workload);
    fn set_enrollment(&self, enrollment: Option<Enrollment>);
    fn discover_devices(&self) -> Result<Vec<orbist_protocol::fleet::DiscoveredDevice>, String> {
        orbist_trace::skip!("Fixtures have no live discovery daemon");
        self.set_enrollment(Some(Enrollment::default()));
        Ok(Vec::new())
    }
    fn authorize_pairing(
        &self,
        _name: &str,
        _profile: orbist_protocol::cloud::Profile,
        _address: Option<&str>,
        _fingerprint: Option<&str>,
    ) -> Result<orbist_protocol::fleet::PairingView, String> {
        orbist_trace::skip!("Fixtures use in-memory pairing state only");
        Err("Live pairing unavailable in fixture mode".to_owned())
    }
    fn cancel_pairing(&self, _offer_id: &str) -> Result<(), String> {
        orbist_trace::skip!("Fixtures cancel pairing in memory");
        Ok(())
    }
    fn revoke_pairing(&self, _target: &str) -> Result<(), String> {
        orbist_trace::skip!("Fixtures revoke pairing in memory");
        Ok(())
    }
    fn edit_machine_setting(
        &self,
        _node: &str,
        _key: &str,
        _value: &str,
    ) -> Result<orbist_protocol::fleet::MachineConfigurationView, String> {
        orbist_trace::skip!("Fixtures do not mutate backend machine config");
        Err("Live machine configuration unavailable in fixture mode".to_owned())
    }
    fn resolve_setting_conflict(
        &self,
        _node: &str,
        _key: &str,
        _keep_ours: bool,
    ) -> Result<orbist_protocol::fleet::MachineConfigurationView, String> {
        orbist_trace::skip!("Fixtures do not mutate backend machine config");
        Err("Live conflict resolution unavailable in fixture mode".to_owned())
    }
    fn set_standalone_homes(
        &self,
        _node: &str,
        _enabled: bool,
    ) -> Result<orbist_protocol::fleet::MachineConfigurationView, String> {
        orbist_trace::skip!("Fixtures do not persist standalone home toggle");
        Err("Live standalone home management unavailable in fixture mode".to_owned())
    }
    fn preview_import_home(
        &self,
        _source: &str,
        _local: bool,
    ) -> Result<serde_json::Value, String> {
        orbist_trace::skip!("Fixtures have no filesystem import scanner");
        Err("Live home import unavailable in fixture mode".to_owned())
    }
    fn import_home(
        &self,
        _source: &str,
        _destination: &str,
        _local: bool,
        _acknowledge: bool,
        _open_pr: bool,
    ) -> Result<serde_json::Value, String> {
        orbist_trace::skip!("Fixtures cannot write imported home files");
        Err("Live home import unavailable in fixture mode".to_owned())
    }
    fn retry_move(&self);
    fn cancel_home_move(&self, _id: &str) {
        orbist_trace::skip!("Default action for sources without live fleet controls");
    }
    fn take_over(&self, _confirmed: bool) -> Result<(), String> {
        orbist_trace::skip!("Default action for sources without live fleet controls");
        Ok(())
    }
    fn planned_takeover(&self, _target: &str) {
        orbist_trace::skip!("Default action for sources without live fleet controls");
    }
    fn device_action(&self, name: &str, action: DeviceAction);
    fn end_connection(&self, address: &str);
    fn decide_desktop(&self, request: &orbist_protocol::DesktopRequest, allow: bool);
    fn invite_phone(&self);
    fn revoke_invites(&self);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    pub name: String,
    pub preferred: String,
    pub fallback: String,
    pub reasoning: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRoute {
    pub kind: String,
    pub model: String,
    pub reasoning: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionTarget {
    Clef,
    Clairic,
    Jev,
    Gemini,
    CheapestSlotted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct System1Config {
    pub enabled: bool,
    pub chain: Vec<DecisionTarget>,
    pub skills: bool,
    pub compress: bool,
    pub prune: bool,
    pub terse: bool,
    pub standalone: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct System1Snapshot {
    pub machine: String,
    pub project: Option<String>,
    pub revision: u64,
    pub applied_revision: u64,
    pub effective: System1Config,
    pub pending: Option<System1Config>,
    pub hooks: Vec<String>,
    pub outage: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct System1Usage {
    pub hooks: Vec<String>,
    pub before: u64,
    pub after: u64,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub usd_micros: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelBoard {
    pub limits: orbist_engine::execution::limits::Limits,
    pub system1: Option<System1Snapshot>,
    pub levels: Vec<Level>,
    pub decisions: String,
    pub decisions_uses: String,
    pub web_search: String,
    pub web_search_uses: u64,
    pub web_search_active: bool,
    pub image: String,
    pub image_uses: u64,
    pub image_active: bool,
    pub routing_mode: usize,
    pub compare: String,
    pub tasks: Vec<TaskRoute>,
    pub ask_above: String,
    pub summarize: usize,
    pub reporting: bool,
    pub skills: String,
    pub route: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelSlot {
    Level(usize),
    Task(usize),
    Decisions,
    Image,
    Mate,
}

pub const ROUTING_MODES: [&str; 3] = ["Active", "Preview", "Upstream"];
pub const REASONING: [&str; 3] = ["Low", "Medium", "High"];
pub const SUMMARIZE: [&str; 2] = ["Automatic", "Each model's limit"];
pub const MODELS: [&str; 6] = [
    "claude-haiku-5-5",
    "claude-sonnet-5-5",
    "claude-fable-5",
    "gpt-5.5",
    "gpt-5.5-mini",
    "gemini-3-pro",
];
pub const IMAGE_MODELS: [&str; 2] = ["gpt-image-1", "gemini-3-pro-image"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharingPreview {
    pub destination: String,
    pub payload: String,
    pub never_included: String,
    pub disclosures: Vec<(String, String)>,
}

pub trait ModelSource {
    fn edit_system1(&self, config: &System1Config) -> Result<(), String>;
    fn models(&self) -> ModelBoard;
    fn set_routing_mode(&self, mode: usize);
    fn set_limits(&self, limits: &orbist_engine::execution::limits::Limits) -> Result<(), String>;
    fn set_model(&self, slot: ModelSlot, model: &str);
    fn set_reasoning(&self, slot: ModelSlot, reasoning: usize);
    fn set_summarize(&self, choice: usize);
    fn set_reporting(&self, on: bool);
    fn configure_media_provider(
        &self,
        kind: orbist_protocol::MediaKind,
        name: &str,
        model: &str,
        endpoint: &str,
        api_key: Option<&str>,
    ) -> Result<(), String>;
    fn withdraw_media_provider(&self, kind: orbist_protocol::MediaKind) -> Result<(), String>;
    fn sharing_preview(&self) -> Option<SharingPreview> {
        orbist_trace::skip!("Default no-op preview for sources without live diagnostic sharing");
        None
    }
    fn approve_reporting(&self) {
        orbist_trace::skip!("Default no-op approval for sources without live diagnostic sharing");
    }
    fn decline_reporting(&self) {
        orbist_trace::skip!("Default no-op decline for sources without live diagnostic sharing");
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CostKind {
    #[default]
    Unknown,
    Reported,
    Estimated,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Amount {
    pub tokens: String,
    pub cost: String,
    pub cost_kind: CostKind,
}

impl Amount {
    #[must_use]
    pub fn shown(&self, dollars: bool) -> &str {
        if dollars { &self.cost } else { &self.tokens }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Day {
    pub date: String,
    pub amount: Amount,
    pub share: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkShare {
    pub name: String,
    pub share: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSpend {
    pub model: String,
    pub provider: String,
    pub amount: Amount,
    pub share: u8,
    pub parts: [(String, u8); 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Fine,
    Warning,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSpend {
    pub key: String,
    pub title: String,
    pub provider: String,
    pub amount: Amount,
    pub rank: u32,
    pub tone: Tone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageBoard {
    pub context_days: Vec<String>,
    pub savings: Vec<System1Usage>,
    pub days: u16,
    pub total: Amount,
    pub per_day: Amount,
    pub per_task: Amount,
    pub daily: Vec<Day>,
    pub work: Vec<WorkShare>,
    pub models: Vec<ModelSpend>,
    pub recent: Vec<TaskSpend>,
    pub shortages: Vec<Shortage>,
    pub stale_as_of: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortage {
    pub affected: String,
    pub shortfall: String,
    pub resets: Option<String>,
    pub remedy: String,
}

pub const PERIODS: [u16; 3] = [7, 30, 90];

pub trait UsageSource {
    fn usage(&self, days: u16, work: usize) -> UsageBoard;
    fn works(&self) -> Vec<String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Secret {
    pub name: String,
    pub use_note: String,
    pub protected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretBoard {
    pub keyring: String,
    pub unlocked: bool,
    pub secrets: Vec<Secret>,
    pub sites: Vec<(String, u8)>,
    pub reads: Vec<u8>,
    pub scopes: Vec<String>,
}

pub trait SecretSource {
    fn permissions(&self) -> orbist_protocol::local::PermissionView {
        orbist_trace::skip!("Offline settings have no service grants");
        orbist_protocol::local::PermissionView::default()
    }
    fn revoke_always(&self, _id: &str) {
        orbist_trace::skip!("Offline settings have no service grants");
    }
    fn secrets(&self) -> SecretBoard;
    fn end_access(&self, name: &str);
    fn add_secret(&self, name: &str, value: &str) -> Result<(), String>;
    fn secret_value(&self, name: &str) -> Option<String>;
    fn check_keyring(&self);
    fn delete_history(&self);
    fn export_history(&self) -> Result<String, String>;
    fn check_secret(&self, name: &str) -> Result<(), String>;
    fn pi_key(&self, _provider: &str, _key: String) -> Result<(), String> {
        orbist_trace::skip!("Fixture sources have no vault");
        Err("Host vault unavailable".into())
    }
    fn custom_endpoint(&self, base: &str, key: String) -> Result<(), String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Server {
    Service,
    Coordinator { command: String, host: String },
    Addressed { url: String },
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Integration {
    pub name: String,
    pub signed_in: Option<String>,
    pub healthy: bool,
    pub checked_at: Option<u64>,
    pub checked: bool,
    pub paused: bool,
    pub server: Server,
    pub actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub name: String,
    pub ask: bool,
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub email: String,
    pub signed_in_on: (usize, usize),
    pub saved_integrations: Option<usize>,
    pub notes: u32,
    pub google_content: String,
}

pub trait IntegrationSource {
    fn integration_request(
        &self,
        request: orbist_protocol::LocalRequest,
    ) -> Result<Option<String>, String>;
    fn integrations(&self) -> Vec<Integration>;
    fn set_paused(&self, name: &str, paused: bool);
    fn set_action(&self, name: &str, action: &str, on: bool);
    fn check_integration(&self, name: &str);
    fn remove_integration(&self, name: &str);
    fn identity(&self) -> Identity;
    fn forge(&self) -> ForgeBoard;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub provider: String,
    pub name: String,
    pub plan: String,
    pub method: String,
    pub version: String,
    pub holder: Option<String>,
    pub first_mate: bool,
    pub used: Option<u8>,
    pub expected: Option<u8>,
    pub reset: Option<String>,
    pub machines: Vec<String>,
    pub active: bool,
    pub paused: bool,
}

impl Account {
    #[must_use]
    pub fn id(&self) -> String {
        format!("{} · {}", self.provider, self.name)
    }

    #[must_use]
    pub fn behind(&self) -> bool {
        orbist_trace::skip!("Derives the pace color while drawing account rows");
        matches!((self.used,self.expected), (Some(used),Some(expected)) if used > expected.saturating_add(4))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntelligenceBoard {
    pub starting: Option<String>,
    pub sign_ins: Vec<orbist_protocol::AccountSignInView>,
    pub remote: bool,
    pub provider_modes: std::collections::BTreeMap<String, bool>,
    pub accounts: Vec<Account>,
    pub as_of: String,
    pub mate_model: String,
    pub mate_account: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountChange {
    Activate,
    Pause,
    Disconnect,
    FirstMate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    Start {
        provider: String,
        device: bool,
        replace: Option<String>,
    },
    Submit(String, String),
    Cancel(String),
    Forge {
        forge: String,
        existing: bool,
    },
    CancelForge(String),
    Disconnect(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForgeBoard {
    pub remote: bool,
    pub connected: Option<String>,
    pub sign_ins: Vec<orbist_protocol::AccountSignInView>,
}

pub trait IntelligenceSource {
    fn account_sign_in(&self, request: SignIn) -> Result<(), String>;
    fn intelligence(&self) -> IntelligenceBoard;
    fn set_provider_mode(&self, provider: &str, one_active: bool);
    fn refresh_accounts(&self);
    fn configure_account(
        &self,
        _id: &str,
        _setting: orbist_protocol::local::AccountSetting,
        _value: String,
    ) -> Result<(), String> {
        orbist_trace::skip!("Only a connected service persists account settings");
        Err("Connect to the Orbist service".into())
    }
    fn change_account(&self, id: &str, change: AccountChange);
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Shown,
    Collapsed,
    Hidden,
}

impl Visibility {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Shown => "Shown",
            Self::Collapsed => "Collapsed",
            Self::Hidden => "Hidden",
        }
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Shown => Self::Collapsed,
            Self::Collapsed => Self::Hidden,
            Self::Hidden => Self::Shown,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PanelEntry {
    pub name: String,
    pub right: bool,
    pub bottom: bool,
    pub only: Option<String>,
    pub visibility: Visibility,
    pub empty_note: Option<String>,
}

pub struct BatchMember {
    pub project: usize,
    pub name: String,
    pub task: String,
    pub step: orbist_engine::execution::forge::live::Step,
    pub held: bool,
    pub paused: bool,
}

pub trait PanelSource {
    fn batches(&self) -> Vec<BatchMember> {
        orbist_trace::skip!("Fixture workspaces have no delivery journal");
        Vec::new()
    }

    fn panel_entries(&self) -> Vec<PanelEntry>;
    fn panel_visibility(&self, name: &str) -> Visibility {
        self.panel_entries()
            .into_iter()
            .find(|entry| entry.name == name)
            .map_or(Visibility::Hidden, |entry| entry.visibility)
    }
    fn cycle_panel(&self, name: &str);
    fn move_panel(&self, name: &str, right: bool, bottom: bool);
    fn remove_panel(&self, name: &str);
    fn reset_panels(&self);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runbook {
    pub name: String,
    pub hint: String,
    pub on: bool,
    pub yours: bool,
    pub icon: &'static str,
    pub experimental: bool,
}

pub const RUNBOOK_FOLDER: &str = "~/Orbist/runbooks";

pub trait RunbookSource {
    fn runbooks(&self) -> Vec<Runbook>;
    fn copy_runbook(&self, name: &str);
    fn toggle_runbook(&self, name: &str);
    fn proposal(&self) -> Option<Vec<Fact>>;
    fn approve_proposal(&self, wording: Option<&str>);
    fn dismiss_proposal(&self);

    fn suggestions(&self) -> Vec<LiveSuggestion> {
        orbist_trace::skip!("Fixture sources provide no live advice suggestions");
        Vec::new()
    }

    fn approve_suggestion(
        &self,
        _project: u64,
        _kind: &str,
        _subject: &str,
        _wording: Option<&str>,
        _personal: bool,
        _receipt: &str,
    ) {
        orbist_trace::skip!("Fixture sources cannot approve live suggestions");
    }

    fn dismiss_suggestion(&self, _project: u64, _kind: &str, _subject: &str) {
        orbist_trace::skip!("Fixture sources cannot dismiss live suggestions");
    }

    fn active_preferences(&self) -> Vec<ActivePreference> {
        orbist_trace::skip!("Fixture sources provide no active learned preferences");
        Vec::new()
    }

    fn undo_preference(&self, _receipt: &str) {
        orbist_trace::skip!("Fixture sources cannot undo preferences");
    }

    fn promote_preference(&self, _receipt: &str) {
        orbist_trace::skip!("Fixture sources cannot promote preferences");
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub project: String,
    pub when: String,
    pub what: String,
    pub only_if: String,
    pub next_run: String,
    pub approved: Option<String>,
    pub paused: bool,
    pub icon: &'static str,
    pub minutes: u16,
    pub zone: String,
}

impl Rule {
    #[must_use]
    pub fn declared(&self) -> String {
        sentence(&self.when, &self.what, &self.only_if)
    }

    #[must_use]
    pub fn state(&self) -> &'static str {
        match &self.approved {
            _ if self.paused => "Paused",
            Some(text) if *text == self.declared() => "On",
            Some(_) => "Changed, approve again",
            None => "Draft",
        }
    }

    #[must_use]
    pub fn schedule(&self) -> (&str, &str) {
        self.when
            .split_once(" at ")
            .unwrap_or((self.when.as_str(), ""))
    }
}

#[must_use]
pub fn sentence(when: &str, what: &str, only_if: &str) -> String {
    if only_if.is_empty() {
        format!("When {when}, {what}")
    } else {
        format!("When {when}, {what} Only if {only_if}.")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleDraft {
    pub when: String,
    pub what: String,
    pub only_if: String,
    pub minutes: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleChoice {
    Frequency(String),
    Zone(String),
    Project(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub name: String,
    pub checked: String,
    pub computer: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeavySummary {
    pub allowlist: Vec<String>,
    pub cpu_percent: u8,
    pub ram_mib: u64,
    pub last_command: Option<String>,
    pub last_succeeded: Option<bool>,
    pub hook_failure: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundService {
    pub supported: bool,
    pub authorized: Option<bool>,
    pub last_action: Option<String>,
}

pub const FREQUENCIES: [&str; 5] = [
    "every day",
    "every Monday",
    "every Friday",
    "issue",
    "pull_request",
];
pub const ZONES: [&str; 3] = ["Europe/Berlin", "UTC", "America/New_York"];

pub trait AutomationSource {
    fn create_rule(&self);
    fn pause_rule(&self, index: usize, paused: bool);
    fn all_paused(&self) -> bool {
        orbist_trace::skip!("Read fixture pause state");
        let rules = self.rules();
        !rules.is_empty() && rules.iter().all(|rule| rule.paused)
    }
    fn inbox(&self) -> Vec<String> {
        orbist_trace::skip!("No outside items in sample settings");
        Vec::new()
    }
    fn branch(&self, _index: usize) -> String {
        orbist_trace::skip!("Sample default branch");
        "main".into()
    }

    fn rules(&self) -> Vec<Rule>;
    fn pause_all(&self);
    fn resume_all(&self);
    fn approve(&self, rule: usize, declared: &str) -> bool;
    fn edit_rule(&self, rule: usize, what: &str);
    fn save_rule(&self, rule: usize, draft: &RuleDraft);
    fn choose_rule(&self, rule: usize, choice: &RuleChoice);
    fn delete_rule(&self, rule: usize);
    fn history(&self, rule: usize) -> Vec<(String, String)>;
    fn notes(&self, rule: usize) -> String;
    fn processes(&self) -> Vec<Process>;
    fn check_process(&self, name: &str);
    fn remove_process(&self, name: &str);
    fn heavy_summary(&self) -> Option<HeavySummary> {
        orbist_trace::skip!("Default automation source has no heavy task summary");
        None
    }
    fn background_service(&self) -> Option<BackgroundService> {
        orbist_trace::skip!("Default automation source has no macOS background service report");
        None
    }
    fn restart_fsevents(&self, _confirmed: bool) -> Result<String, String> {
        orbist_trace::skip!("Default automation source cannot restart macOS fseventsd");
        Err("fseventsd is only supported on macOS".to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub tool: String,
    pub args: String,
    pub cost: String,
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub tokens: String,
    pub share: u8,
    pub message: String,
    pub calls: Vec<Call>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    pub key: String,
    pub provider: String,
    pub model: String,
    pub duration: String,
    pub input: String,
    pub output: String,
    pub turns: Vec<Turn>,
    pub done: Option<String>,
}

pub trait ObserveSource {
    fn build(&self) -> Build;
    fn observe_preference(&self) -> bool;
    fn traces(&self) -> Vec<Trace>;
    fn freeze_running(&self) -> bool {
        orbist_trace::skip!("Default freeze status for sources without live freeze recording");
        false
    }
    fn freeze_status(&self) -> String {
        orbist_trace::skip!("Default freeze summary for sources without live freeze recording");
        String::new()
    }
    fn start_freeze(&self) {
        orbist_trace::skip!("Default no-op freeze start for non-live sources");
    }
    fn stop_freeze(&self) {
        orbist_trace::skip!("Default no-op freeze stop for non-live sources");
    }
    fn corpus_status(&self) -> String {
        orbist_trace::skip!("Default corpus status for sources without live corpus export");
        String::new()
    }
    fn export_corpus(&self) {
        orbist_trace::skip!("Default no-op corpus export for non-live sources");
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneralToggle {
    pub on: bool,
    pub unsupported: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneralView {
    pub start_at_login: GeneralToggle,
    pub notify: GeneralToggle,
    pub show_in_dock: GeneralToggle,
    pub keep_files: bool,
    pub keep_days: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeneralChoice {
    StartAtLogin(bool),
    Notify(bool),
    ShowInDock(bool),
    KeepFiles(bool),
    KeepDays(u32),
}

pub const KEEP_DAYS: [u32; 4] = [1, 7, 30, 0];

pub trait GeneralSource {
    fn installed_desktop(&self) -> bool {
        orbist_trace::skip!("A preview cannot remove the installed desktop");
        false
    }
    fn dictation_folder(&self) -> Option<std::path::PathBuf> {
        orbist_trace::skip!("Fixture has no device vault");
        None
    }
    fn general(&self) -> GeneralView;
    fn set_general(&self, choice: GeneralChoice) -> Result<(), String>;
}

pub trait SettingsSources:
    AppearanceSource
    + GeneralSource
    + ProjectSource
    + DeviceSource
    + ModelSource
    + UsageSource
    + SecretSource
    + IntegrationSource
    + IntelligenceSource
    + PanelSource
    + RunbookSource
    + AutomationSource
    + ObserveSource
{
}

impl<T> SettingsSources for T where
    T: AppearanceSource
        + GeneralSource
        + ProjectSource
        + DeviceSource
        + ModelSource
        + UsageSource
        + SecretSource
        + IntegrationSource
        + IntelligenceSource
        + PanelSource
        + RunbookSource
        + AutomationSource
        + ObserveSource
{
}

fn panel(name: &str, right: bool, visibility: Visibility, note: Option<&str>) -> PanelEntry {
    PanelEntry {
        name: name.to_owned(),
        right,
        bottom: false,
        only: None,
        visibility,
        empty_note: note.map(str::to_owned),
    }
}

#[must_use]
pub fn default_panels() -> Vec<PanelEntry> {
    orbist_trace::skip!("Initial panel layout is static");
    vec![
        panel("Activity", false, Visibility::Collapsed, None),
        panel("Tasks", false, Visibility::Collapsed, None),
        panel(
            "Knowledge",
            false,
            Visibility::Collapsed,
            Some("Shows once there is knowledge"),
        ),
        panel("Automation", true, Visibility::Collapsed, None),
        PanelEntry {
            bottom: true,
            ..panel("Batches", true, Visibility::Collapsed, None)
        },
        panel("Crew", true, Visibility::Shown, None),
        PanelEntry {
            bottom: true,
            only: Some("2 projects".to_owned()),
            ..panel(
                "Standup notes",
                true,
                Visibility::Hidden,
                Some("Nothing to show right now"),
            )
        },
    ]
}

pub(crate) fn cycle_panel(panels: &mut [PanelEntry], name: &str) {
    for panel in panels.iter_mut().filter(|panel| panel.name == name) {
        panel.visibility = panel.visibility.next();
    }
}

pub(crate) fn move_panel(panels: &mut Vec<PanelEntry>, name: &str, right: bool, bottom: bool) {
    let Some(at) = panels.iter().position(|panel| panel.name == name) else {
        return;
    };
    let mut moved = panels.remove(at);
    moved.right = right;
    moved.bottom = bottom;
    panels.push(moved);
}

pub(crate) fn worker_exclusions(worker: &orbist_protocol::fleet::Worker, now_ms: u64) -> Vec<&str> {
    orbist_trace::skip!(
        "worker_exclusions is a pure decision or conversion and the caller records the outcome"
    );
    let mut reasons = Vec::new();
    if let Some(reason) = &worker.reason {
        reasons.push(reason.as_str());
    }
    if worker.observed_ms == 0
        || worker.observed_ms > now_ms
        || now_ms - worker.observed_ms > 15_000
    {
        reasons.push(tr!("Readings stale"));
    }
    if worker.mode == orbist_protocol::fleet::Participation::Paused {
        reasons.push(tr!("Paused"));
    }
    if worker.free_slots == 0 {
        reasons.push(tr!("No free slots"));
    }
    reasons
}

pub(crate) fn fleet_time() -> u64 {
    orbist_trace::skip!(
        "fleet_time is a pure decision or conversion and the caller records the outcome"
    );
    jiff::Timestamp::now().as_millisecond().unsigned_abs()
}
