pub use orbist_cloud::{
    Binding, Category, Destination, Id, Issuer, NetworkMode, Phase, ProviderKind, Reason, Resource,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: u16 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change<T> {
    pub version: u16,
    pub workspace: Id,
    pub expected: u64,
    pub value: T,
}
impl<T> Change<T> {
    pub fn new(view: &CloudView, value: T) -> Self {
        Self {
            version: view.version,
            workspace: view.workspace,
            expected: view.revision,
            value,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Discovery,
    Sync,
    History,
    Backup,
    Relay,
    Inbox,
    Witness,
    Health,
    Push,
}
impl Capability {
    pub const ALL: [Self; 9] = [
        Self::Discovery,
        Self::Sync,
        Self::History,
        Self::Backup,
        Self::Relay,
        Self::Inbox,
        Self::Witness,
        Self::Health,
        Self::Push,
    ];
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteChange {
    pub primary: Destination,
    pub overrides: BTreeMap<Capability, Destination>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub resource: Resource,
    pub used: u64,
    pub limit: u64,
    pub reset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Effective {
    pub capability: Capability,
    pub destination: Destination,
    pub inherited: bool,
    pub scopes: Vec<Binding>,
    pub limits: Vec<Usage>,
    pub status: Result<(), Reason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovePlan {
    pub id: Id,
    pub routes: RouteChange,
    pub changed: Vec<Effective>,
    pub categories: Vec<Category>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedPlan {
    pub id: Id,
    pub routes: RouteChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveStatus {
    pub id: Id,
    pub from: Destination,
    pub to: Destination,
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedPrune {
    pub id: Id,
    pub source: Destination,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpgradeChoice {
    Automatic,
    Pin,
    Confirm(Id),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInChoice {
    Skip,
    GitHub,
    Google,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityView {
    pub skipped: bool,
    pub issuer: Option<Issuer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub locked: Vec<Id>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceApproval {
    pub device: Id,
    pub challenge: Id,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyChange {
    pub excluded: BTreeSet<Category>,
    pub retention: u32,
    pub edits: Option<Destination>,
    pub secrets: Option<Id>,
}
impl Default for PolicyChange {
    fn default() -> Self {
        Self {
            excluded: BTreeSet::new(),
            retention: 10,
            edits: None,
            secrets: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncState {
    pub destination: Destination,
    pub categories: Vec<Category>,
    pub last: Option<(u64, u64)>,
    pub stalled: Option<Reason>,
    pub pending: u64,
    pub retry_at: Option<u64>,
    pub policy: PolicyChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    pub conflict: Id,
    pub choice: Id,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Ours,
    Theirs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictView {
    pub category: Category,
    pub field: String,
    pub ours: Option<serde_json::Value>,
    pub theirs: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncConflicts {
    pub version: u16,
    pub workspace: Id,
    pub revision: u64,
    pub remote: Option<u64>,
    pub conflicts: Vec<ConflictView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConflictChoice {
    pub category: Category,
    pub field: String,
    pub side: Side,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConflictResolution {
    pub choices: Vec<ConflictChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KitExport {
    pub request: Id,
    pub kept_offline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnlockMethod {
    AccountKit(String),
    WorkspaceKit(String),
    DeviceApproval(DeviceApproval),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnlockRequest {
    pub workspace: Id,
    pub method: UnlockMethod,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreRequest {
    pub copy: Id,
    pub proof: Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    pub id: Id,
    pub workspace: Id,
    pub revision: u64,
    pub confirmed_at: u64,
    pub destination: Id,
    pub local_bytes_at_risk: u64,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanMode {
    #[default]
    Off,
    Once,
    Continuous,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanRequest {
    pub device: Id,
    pub mode: ScanMode,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryEdit {
    pub device: Id,
    pub item: Id,
    pub correction: Option<Id>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoChoice {
    #[default]
    Local,
    PrivateGitHub(Id),
    Existing(Id),
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryView {
    pub device: Id,
    pub mode: ScanMode,
    pub repo: RepoChoice,
    pub items: BTreeMap<Id, String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub push_opt_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pr: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    Personal,
    Worker,
    Restricted,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupRequest {
    pub device: Id,
    pub template: Id,
    pub profile: Profile,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStepView {
    pub id: String,
    pub label: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionView {
    pub id: Id,
    pub request: SetupRequest,
    pub steps: Vec<String>,
    pub ready: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub step_details: Vec<SetupStepView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_rollback: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryQuery {
    pub device: Id,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerChange {
    pub device: Id,
    pub wake: bool,
    pub sleep: bool,
    pub start_hour: u8,
    pub end_hour: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Wake,
    Sleep,
    Reclaim(Id),
    LimitConcurrency(u32),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaintenanceRequest {
    pub device: Id,
    pub action: Action,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub applied: bool,
    pub reason: String,
    pub reclaimed: u64,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthView {
    pub device: Id,
    pub last_contact: Option<u64>,
    pub stale: bool,
    pub power: String,
    pub free_memory: Option<u64>,
    pub agent_slots: u32,
    pub build_slots: u32,
    pub recommendation: String,
    pub policy: PowerChange,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPage {
    pub device: Id,
    pub entries: Vec<String>,
    pub sessions: Vec<SessionView>,
    pub next: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSetup {
    pub kind: ProviderKind,
    pub missing: Vec<String>,
    pub problem: Option<Reason>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudView {
    /// Older coordinators do not report which issuers they support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<Vec<Issuer>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provider_setup: Vec<ProviderSetup>,
    #[serde(default)]
    pub destinations: Vec<Destination>,
    #[serde(default)]
    pub device_names: BTreeMap<Id, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Id>,
    #[serde(default)]
    pub network: NetworkMode,
    #[serde(default)]
    pub kit_available: bool,
    #[serde(default)]
    pub unlocked_workspaces: Vec<Id>,
    #[serde(default)]
    pub secret_recipients: Vec<(Id, String)>,
    pub version: u16,
    pub workspace: Id,
    pub revision: u64,
    pub routes: RouteChange,
    pub effective: Vec<Effective>,
    pub migration: Option<MoveStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_id: Option<Id>,
    pub pinned: bool,
    pub identity: IdentityView,
    pub sync: SyncState,
    pub inventory: InventoryView,
    pub sessions: Vec<SessionView>,
    pub health: Vec<HealthView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub challenges: Vec<ChallengeView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<CloudDeviceView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengeView {
    pub id: Id,
    pub device: Id,
    pub target: String,
    pub role: String,
    pub expires: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudDeviceView {
    pub id: Id,
    pub name: String,
}
