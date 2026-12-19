use crate::cloud::{
    ApprovedPlan, ApprovedPrune, Change, CloudView, ConflictResolution, Decision, Destination,
    DeviceApproval, HealthView, HistoryPage, HistoryQuery, Id, IdentityView, InventoryEdit,
    InventoryView, KitExport, MaintenanceRequest, MovePlan, MoveStatus, NetworkMode, PolicyChange,
    PowerChange, Preview, RepoChoice, Resolution, RestoreRequest, RouteChange, ScanRequest,
    SessionView, SetupRequest, SignInChoice, SyncConflicts, SyncState, UnlockRequest,
    UpgradeChoice,
};
use orbist_domain::projects::{GitTarget, NavigationTarget};
pub use orbist_system1::{Handle, HookEvent, HookResult, Overrides, Page, Scope, Snapshot};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Command, Role};

pub const RESTART_DEFERRED: &str = "service restart deferred";
pub const NOT_DESKTOP_STARTED: &str = "service was not started by the desktop";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserAction {
    Frame,
    Grant(String),
    Open(String),
    Revoke(String),
    Take,
    Return,
    Click(usize),
    Input(String),
    SignIn(String),
    AgentInput(String),
}

impl std::fmt::Debug for BrowserAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        orbist_trace::skip!("Never format private page input or addresses");
        f.write_str("BrowserAction")
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserFrame {
    pub address: String,
    pub text: String,
    pub controls: Vec<String>,
    pub grants: Vec<String>,
    pub held: bool,
    pub password: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopRequest {
    pub id: String,
    pub fingerprint: String,
    pub role: Role,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalLifetime {
    #[default]
    Once,
    AlwaysV1,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionView {
    pub managed: Option<(String, usize)>,
    pub grants: Vec<GrantView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantView {
    pub id: String,
    pub summary: String,
    pub ended: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential(pub String);

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        orbist_trace::skip!("Never format a local credential");
        f.write_str("[redacted]")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, strum_macros::IntoStaticStr)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum LocalRequest {
    Browser {
        task: String,
        action: BrowserAction,
    },
    Fleet(crate::fleet::Action),
    MachinePolicy {
        node: Option<String>,
        update: Option<serde_json::Value>,
    },
    CloudStatus(Id),
    PlanCloud(Change<RouteChange>),
    ApplyCloud(Change<ApprovedPlan>),
    ResumeMove(Change<Id>),
    RollbackMove(Change<Id>),
    CleanupSource(Change<ApprovedPrune>),
    UpgradeService(Change<UpgradeChoice>),
    SignIn(Change<SignInChoice>),
    ApproveDevice(Change<DeviceApproval>),
    RevokeDevice(Change<Id>),
    SetSync(Change<PolicyChange>),
    RetrySync(Change<Destination>),
    ResolveSync(Change<Resolution>),
    SyncConflicts(Id),
    ResolveConflicts(Change<ConflictResolution>),
    SetNetworkMode(Change<NetworkMode>),
    RequestKitExport(Id),
    ExportAccountKit(Change<KitExport>),
    RetireAccountKit(Change<bool>),
    UnlockWorkspace(Change<UnlockRequest>),
    PreviewRestore(Change<RestoreRequest>),
    ConfirmRestore(Change<Id>),
    ScanMachine(Change<ScanRequest>),
    EditInventory(Change<InventoryEdit>),
    ConfigureInventory(Change<RepoChoice>),
    StartSetup(Change<SetupRequest>),
    ResumeSetup(Change<Id>),
    RollbackSetup(Change<Id>),
    DeviceHealth(Id),
    DeviceHistory(HistoryQuery),
    SetPower(Change<PowerChange>),
    Maintain(Change<MaintenanceRequest>),
    QueueMobile(Change<Id>),
    ReadSystem1 {
        scope: Scope,
    },
    EditSystem1 {
        scope: Scope,
        revision: u64,
        computer_revision: u64,
        overrides: Overrides,
    },
    System1Hook {
        event: HookEvent,
    },
    RequerySystem1 {
        handle: Handle,
        offset: u64,
        limit: u32,
    },
    Submit(Command),
    Select {
        target: NavigationTarget,
    },
    Answer {
        task: String,
        question: String,
        answer: String,
    },
    Decide {
        card: String,
        update: String,
        answer: String,
    },
    ReadPermissions,
    RevokeAlways {
        id: String,
    },
    Approve {
        #[serde(default)]
        lifetime: ApprovalLifetime,
        approval: String,
        allow: bool,
    },
    ReconcileEffect {
        task: String,
        effect: String,
    },
    RestoreCheckpoint {
        task: String,
        at: u64,
    },
    RewindConversation {
        task: String,
        at: u64,
    },
    Retry {
        task: String,
    },
    Stop {
        task: String,
    },
    Steer {
        task: String,
        message: String,
    },
    SteerRun {
        task: String,
        target: String,
        message: String,
    },
    RequestDesktop {
        fingerprint: String,
        role: Role,
    },
    DecideDesktop {
        request: DesktopRequest,
        allow: bool,
    },
    AllowDesktop {
        fingerprint: String,
        role: Role,
    },
    ForgetDesktop {
        fingerprint: String,
    },
    InvitePhone,
    RevokeInvites,
    RemovePhone {
        device: String,
    },
    ChooseLogin {
        agent: String,
        mode: String,
    },
    Tools {
        agent: String,
    },
    Tool {
        agent: String,
        name: String,
        arguments: Value,
    },
    View,
    Status,
    Watch,
    Shutdown,
    ShutdownIfIdle {
        watching: u32,
    },
    Keyed {
        key: String,
        request: Box<LocalRequest>,
    },
    Records {
        scope: String,
    },
    ExportData {
        scopes: Vec<String>,
    },
    PreviewRetain {
        scope: String,
        older_than: u64,
    },
    ConfirmRetain {
        scope: String,
        older_than: u64,
        confirm_scope: String,
        confirm_older_than: u64,
    },
    ResetData {
        scopes: Vec<String>,
        confirm_scopes: Vec<String>,
    },
    AddProject {
        folder: String,
        goal: String,
    },
    RemoveProject {
        project: u64,
    },
    EditProject {
        project: u64,
        edit: ProjectEdit,
    },
    SetRunLimits {
        task: Option<String>,
        limits: Value,
    },
    ContextUsage,
    SetRoutingMode {
        mode: String,
    },
    SetProviderMode {
        provider: String,
        one_active: bool,
    },
    DecideRoute {
        task: String,
    },
    SelectModel {
        slot: String,
        harness: Value,
        model: Value,
    },
    EditRule {
        rule: u64,
        edit: RuleEdit,
    },
    RemoveRule {
        rule: u64,
    },
    CopyRunbook {
        name: String,
        project: u64,
    },
    EnableRunbook {
        project: u64,
        name: String,
        enabled: bool,
    },
    ApproveProposal {
        name: String,
        wording: Option<String>,
    },
    DismissProposal {
        name: String,
    },
    RemoveJob {
        scope: String,
        pid: u32,
    },
    CheckProcess {
        pid: u32,
        scope: String,
    },
    SetHeavyConfig {
        allowlist: Vec<String>,
        #[serde(default)]
        pre_hook: Option<String>,
        #[serde(default)]
        post_hook: Option<String>,
    },
    RunHeavy {
        task: String,
        command: String,
        #[serde(default)]
        effect: Option<String>,
    },
    ServiceReport,
    RunServiceAction {
        action: String,
        #[serde(default)]
        confirmed: bool,
    },
    Follow {
        target: NavigationTarget,
        task: String,
        notice: String,
    },
    Revoke {
        node: String,
    },
    DeviceUpdate {
        node: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    DeviceRestart {
        node: String,
    },
    RenameDevice {
        node: String,
        name: String,
    },
    ChangeDeviceAddress {
        node: String,
        address: String,
    },
    DiscoverDevices,
    AuthorizeDevice {
        name: String,
        profile: crate::cloud::Profile,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        address: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fingerprint: Option<String>,
    },
    CancelPairing {
        offer_id: String,
    },
    RevokePairing {
        target: String,
    },
    MachineConfiguration {
        node: String,
    },
    EditMachineSetting {
        node: String,
        key: String,
        value: String,
    },
    ResolveSettingConflict {
        node: String,
        key: String,
        keep_ours: bool,
    },
    SetStandaloneHomes {
        node: String,
        enabled: bool,
    },
    PreviewImportHome {
        source: String,
        local: bool,
    },
    ImportHome {
        source: String,
        destination: String,
        local: bool,
        acknowledge: bool,
        #[serde(default)]
        open_pr: bool,
    },
    CorrectInventory {
        device: Id,
        item: Id,
        value: String,
    },
    SetInventoryPush {
        device: Id,
        opt_in: bool,
    },
    StoreCredential {
        name: String,
        value: Credential,
    },
    PiKey {
        provider: String,
        key: Credential,
    },
    CustomEndpoint {
        base: String,
        key: Credential,
    },
    CheckSecret {
        name: String,
    },
    SaveSecret {
        name: String,
        use_note: String,
    },
    RemoveSecret {
        name: String,
    },
    ConfigureAccount {
        identity: String,
        setting: AccountSetting,
        value: String,
    },
    AdmitSharedRun {
        identity: String,
        workspace: String,
        run: String,
    },
    ChangeAccount {
        identity: String,
        change: AccountAction,
    },
    RefreshQuota,
    StartAccountSignIn {
        provider: String,
        #[serde(default)]
        device: bool,
    },
    AccountSignInCode {
        session: String,
        code: String,
    },
    CancelAccountSignIn {
        session: String,
    },
    StartForgeSignIn {
        forge: String,
        #[serde(default)]
        existing: bool,
    },
    CancelForgeSignIn {
        session: String,
    },
    Deliver {
        task: String,
        update: String,
        action: String,
    },
    DisconnectForge {
        forge: String,
    },
    ConfigureIntegration {
        name: String,
        endpoint: String,
    },
    CheckIntegration {
        name: String,
    },
    SetIntegrationPolicy {
        name: String,
        action: String,
        ask: bool,
    },
    InvokeIntegration {
        name: String,
        action: String,
        arguments: serde_json::Value,
        confirmed: bool,
    },
    EnableIntegration {
        name: String,
        enabled: bool,
    },
    EnableAction {
        name: String,
        action: String,
        enabled: bool,
    },
    RemoveIntegration {
        name: String,
    },
    StartHomeMove {
        target: String,
    },
    CancelHomeMove {
        id: String,
    },
    RetryHomeMove {
        id: String,
    },
    ManualTakeover {
        confirmed: bool,
    },
    PlannedTakeover {
        target: String,
    },
    AppointStandby {
        node: String,
    },
    AppointWitness {
        node: String,
    },
    SetPhoneApprover {
        pin: String,
        enabled: bool,
    },
    ConfigureMediaProvider {
        kind: MediaKind,
        name: String,
        #[serde(default)]
        model: String,
        #[serde(default)]
        endpoint: String,
        #[serde(default)]
        api_key: Option<String>,
    },
    WithdrawMediaProvider {
        kind: MediaKind,
    },
    InvokeMediaProvider {
        kind: MediaKind,
        effect: String,
        prompt: String,
    },
    ExpireSession {
        task: String,
    },
    TeachLesson {
        project: u64,
        lesson: String,
    },
    RecallLessons {
        project: u64,
    },
    SaveRunbook {
        project: u64,
        name: String,
        steps: String,
    },
    AllowCommands {
        task: String,
        limit: u32,
    },
    WithdrawCommands {
        task: String,
    },
    RunCommand {
        task: String,
        command: String,
    },
    CommandRecord {
        task: String,
    },
    DeviceConfig {
        device: Option<crate::NodeKey>,
    },
    SetDeviceSetting {
        device: Option<crate::NodeKey>,
        key: crate::control::SettingKey,
        value: crate::control::SettingValue,
        base_revision: u64,
    },
    DeviceSignIn {
        device: crate::NodeKey,
    },
    ApplySetting {
        name: String,
        revision: u64,
        value: String,
    },
    AppliedSettings,
    StartHeavy {
        task: String,
        command: String,
    },
    HeavyStatus,
    StopHeavy,
    PinTask {
        task: String,
    },
    CloseTask {
        task: String,
        at: u64,
    },
    RetainTasks {
        cutoff: u64,
        confirmed: bool,
    },
    ExportHistory,
    SetCopyRetention {
        days: Option<u32>,
    },
    CreateWorkspace {
        name: String,
    },
    SwitchWorkspace {
        workspace: String,
    },
    AddRepository {
        project: u64,
        folder: String,
    },
    RemoveRepository {
        project: u64,
        repository: u64,
    },
    MoveRepository {
        project: u64,
        repository: u64,
        destination: String,
    },
    SelectRepository {
        project: u64,
        repository: u64,
    },
    RunGit {
        target: GitTarget,
        arguments: Vec<String>,
    },
    ListKnowledge,
    SaveKnowledge {
        id: String,
        collection: String,
        kind: KnowledgeKind,
        text: String,
        source: String,
    },
    RemoveKnowledge {
        id: String,
    },
    EnableKnowledgeCollection {
        collection: String,
        enabled: bool,
    },
    NoteKnowledgeUsed {
        task: String,
        entry: String,
    },
    ShareArtifact {
        task: String,
        name: String,
    },
    OpenArtifact {
        task: String,
        name: String,
    },
    SetSpecLocation {
        project: u64,
        path: String,
    },
    PublishSpec {
        project: u64,
        update: String,
        base: String,
        content: String,
    },
    SaveInstructions {
        project: u64,
        shared: String,
        private: String,
    },
    CheckDrift {
        project: u64,
        spec: String,
        documentation: String,
        code: String,
        tests: String,
        settings: Vec<String>,
    },
    NoteCorrection {
        project: u64,
        correction: String,
        evidence: String,
    },
    NoteFailure {
        project: u64,
        failure: String,
        evidence: String,
        reproducible: bool,
    },
    ApproveSuggestion {
        project: u64,
        kind: String,
        subject: String,
        wording: Option<String>,
        personal: bool,
        receipt: String,
    },
    DismissSuggestion {
        project: u64,
        kind: String,
        subject: String,
    },
    UndoPreference {
        receipt: String,
    },
    PromotePreference {
        receipt: String,
    },
    RecordEvidence {
        task: String,
        criterion: Option<String>,
        check: Option<String>,
        finish: bool,
    },
    PinNote {
        note: PinnedNoteView,
    },
    UnpinNote {
        id: String,
    },
    ApproveAlways {
        approval: String,
    },
    StartFreeze {
        threshold_ms: u64,
        limit: usize,
    },
    StopFreeze,
    ExportCorpus {
        path: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Search,
    Image,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountSetting {
    Rename,
    Model,
    Price,
    Budget,
    UseOn,
    FirstMate,
    Crewmate,
    Share,
    Reserve,
    Cap,
    Cooldown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountAction {
    Activate,
    Pause,
    Disconnect,
    FirstMate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum ProjectEdit {
    Appearance([u8; 2]),
    Name(String),
    Tag(String),
    Rigor(usize),
    CostLimit(usize),
    Cap(u64),
    Grant(String, bool),
    Delivery(usize),
    Autonomy(usize),
    Priority(String),
    SpecPath(String),
    AskBeforeTools(bool),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum RuleEdit {
    Create,
    Pause(bool),
    PauseAll(bool),
    Approve(String),
    What(String),
    Draft {
        when: String,
        what: String,
        only_if: String,
        minutes: u16,
    },
    Frequency(String),
    Zone(String),
    Project(Option<u64>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum LocalReply {
    Cloud(Box<CloudView>),
    CloudPlan(MovePlan),
    Migration(MoveStatus),
    Identity(IdentityView),
    Sync(SyncState),
    SyncConflicts(SyncConflicts),
    KitRequest(Id),
    AccountKit(String),
    RecoveryPreview(Preview),
    Restored(u64),
    Inventory(InventoryView),
    Setup(SessionView),
    Health(HealthView),
    History(HistoryPage),
    Maintenance(Decision),
    Pending(Id),
    System1(Snapshot),
    System1Conflict(Snapshot),
    System1Hook(HookResult),
    System1Page(Page),
    Done,
    Accepted { task: String },
    View(Box<LocalView>),
    Status(StatusView),
    Tools(Vec<String>),
    Output(Value),
    Refused { reason: String },
    Records { records: Vec<Value> },
    DiscoveredDevices(Vec<crate::fleet::DiscoveredDevice>),
    Pairing(Box<crate::fleet::PairingView>),
    MachineConfiguration(Box<crate::fleet::MachineConfigurationView>),
    ImportPreview(Value),
    FreezeStopped { stalls: Vec<u64>, dropped: usize },
    CorpusExported { path: String, events: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceView {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeKind {
    Finding,
    Reference,
    Direction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeNodeView {
    pub id: String,
    pub collection: String,
    pub kind: KnowledgeKind,
    pub text: String,
    pub source: String,
    pub missing: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeCollectionView {
    pub name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactView {
    pub task: String,
    pub id: String,
    pub name: String,
    pub digest: String,
    pub size: u64,
    pub kind: String,
    #[serde(default)]
    pub missing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskTraceView {
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub criteria: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestionView {
    pub project: u64,
    pub kind: String,
    pub subject: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreferenceView {
    pub receipt: String,
    pub project: Option<u64>,
    pub preference: String,
    pub personal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalView {
    #[serde(default, skip_serializing_if = "crate::fleet::View::is_empty")]
    pub fleet: crate::fleet::View,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud: Option<Box<CloudView>>,
    pub selected: NavigationTarget,
    pub mates: Vec<MateView>,
    pub cards: Vec<CardView>,
    pub notices: Vec<NoticeView>,
    pub runs: Vec<RunView>,
    pub approvals: Vec<ApprovalView>,
    pub turns: Vec<TurnView>,
    pub decisions: Vec<DecisionView>,
    pub logins: Vec<LoginView>,
    pub machines: Vec<MachineView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sign_ins: Vec<AccountSignInView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forge_sign_ins: Vec<AccountSignInView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forge: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workspace: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<WorkspaceView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub knowledge: Vec<KnowledgeNodeView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<KnowledgeCollectionView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<ArtifactView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<SuggestionView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preferences: Vec<PreferenceView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_notes: Vec<PinnedNoteView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedNoteView {
    pub id: String,
    pub task: String,
    pub mate: String,
    pub title: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountSignInState {
    Waiting,
    SignedIn,
    Failed,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSignInView {
    pub session: String,
    pub provider: String,
    pub account: String,
    pub state: AccountSignInState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_code: Option<String>,
    #[serde(default)]
    pub needs_code: bool,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub recovery: String,
    #[serde(default)]
    pub install: String,
    #[serde(default)]
    pub existing: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberHealth {
    Connected,
    Unreachable,
    Retired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberHealthView {
    pub name: String,
    pub role: Role,
    pub health: MemberHealth,
    pub last_contact_ms: Option<u64>,
    pub last_failure: Option<String>,
    pub last_failure_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusView {
    pub now_ms: u64,
    pub members: Vec<MemberHealthView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineView {
    pub name: String,
    pub drivers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MateView {
    pub id: String,
    pub target: NavigationTarget,
    pub name: String,
    pub login_mode: String,
    pub draft: Option<String>,
    pub history: Vec<String>,
    pub crew: Vec<CrewView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recalled: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shared_instructions: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub private_instructions: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub spec_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrewStatus {
    Queued,
    Blocked,
    Asking,
    Working,
    Landed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepState {
    Waiting,
    Ready,
    Working,
    Succeeded,
    Failed,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStepView {
    pub id: String,
    pub title: String,
    pub state: PlanStepState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportView {
    pub task: String,
    pub revision: u64,
    pub body: String,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewView {
    pub revision: u64,
    pub brief: String,
    pub reports: Vec<ReportView>,
    pub ready: bool,
    pub evidence: Option<String>,
}

pub(crate) mod crew_status {
    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    use super::CrewStatus;

    #[derive(Serialize, Deserialize)]
    struct Wire {
        status: CrewStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crew_status: Option<Value>,
    }

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "Serde passes fields by reference"
    )]
    pub fn serialize<S: serde::Serializer>(
        status: &CrewStatus,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        orbist_trace::skip!("Pure compatibility encoding of a crew status tag");
        let (wire_status, crew_status) = match status {
            CrewStatus::Blocked => (CrewStatus::Queued, Some(Value::String("blocked".into()))),
            other => (*other, None),
        };
        Wire {
            status: wire_status,
            crew_status,
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<CrewStatus, D::Error> {
        orbist_trace::skip!("Pure compatibility decoding of a crew status tag");
        let wire = Wire::deserialize(deserializer)?;
        if let Some(value) = wire.crew_status
            && wire.status == CrewStatus::Queued
            && matches!(serde_json::from_value(value), Ok(CrewStatus::Blocked))
        {
            return Ok(CrewStatus::Blocked);
        }
        Ok(wire.status)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrewView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewView>,
    pub task: String,
    pub title: String,
    #[serde(flatten, with = "crew_status")]
    pub status: CrewStatus,
    pub note: String,
    #[serde(default)]
    pub knowledge_used: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<TaskTraceView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub backlogged: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<PlanStepView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    Question,
    Approval,
    Outcome,
    Merge,
    Evidence,
    Attention,
    Consent,
    WhatsNew,
    Drift,
    #[serde(other)]
    Unknown,
}

mod card_kind {
    use super::{CardKind, Deserialize, Serialize};

    #[derive(Serialize, Deserialize)]
    struct Wire {
        kind: CardKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_kind: Option<CardKind>,
    }

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "Serde passes fields by reference"
    )]
    pub fn serialize<S: serde::Serializer>(
        kind: &CardKind,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        orbist_trace::skip!("Pure compatibility encoding of a card tag");
        let extended = !matches!(
            kind,
            CardKind::Question | CardKind::Approval | CardKind::Outcome
        );
        Wire {
            kind: if extended { CardKind::Outcome } else { *kind },
            card_kind: extended.then_some(*kind),
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<CardKind, D::Error> {
        orbist_trace::skip!("Pure compatibility decoding of a card tag");
        let wire = Wire::deserialize(deserializer)?;
        Ok(match (wire.kind, wire.card_kind) {
            (kind, None) => kind,
            (CardKind::Outcome, Some(kind))
                if !matches!(kind, CardKind::Question | CardKind::Approval) =>
            {
                kind
            }
            _ => CardKind::Unknown,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardView {
    pub id: String,
    pub task: String,
    #[serde(flatten, with = "card_kind")]
    pub kind: CardKind,
    pub lead: String,
    pub update: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeView {
    pub id: String,
    pub task: String,
    pub mate: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steer_target: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub steer_delivered: bool,
    pub task: String,
    #[serde(flatten, with = "crew_status")]
    pub status: CrewStatus,
    pub detail: String,
    pub account: String,
    pub provider: String,
    pub started: u64,
    pub ended: u64,
    pub tools: usize,
    pub tool_limit: usize,
    pub tools_held: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<RecoveryView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryView {
    pub confirmed_at: Option<u64>,
    pub behind_ms: u64,
    pub lag_ms: Option<u64>,
    pub misses: u64,
    pub restored_from: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalView {
    pub id: String,
    pub task: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnView {
    pub task: String,
    pub message: String,
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionView {
    pub card: String,
    pub update: String,
    pub answer: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginView {
    pub account: String,
    pub harness: String,
    pub system: bool,
    pub used_percent: Option<u8>,
}

impl LocalRequest {
    #[must_use]
    pub fn keyed(self, key: String) -> Self {
        Self::Keyed {
            key,
            request: Box::new(self),
        }
    }
    #[must_use]
    pub fn is_cloud(&self) -> bool {
        orbist_trace::skip!("Pure classifier for cloud-scoped LocalRequest variants");
        matches!(
            self,
            Self::CloudStatus(_)
                | Self::PlanCloud(_)
                | Self::ApplyCloud(_)
                | Self::ResumeMove(_)
                | Self::RollbackMove(_)
                | Self::CleanupSource(_)
                | Self::UpgradeService(_)
                | Self::SignIn(_)
                | Self::ApproveDevice(_)
                | Self::RevokeDevice(_)
                | Self::SetSync(_)
                | Self::RetrySync(_)
                | Self::ResolveSync(_)
                | Self::SyncConflicts(_)
                | Self::ResolveConflicts(_)
                | Self::SetNetworkMode(_)
                | Self::RequestKitExport(_)
                | Self::ExportAccountKit(_)
                | Self::RetireAccountKit(_)
                | Self::UnlockWorkspace(_)
                | Self::PreviewRestore(_)
                | Self::ConfirmRestore(_)
                | Self::ScanMachine(_)
                | Self::EditInventory(_)
                | Self::ConfigureInventory(_)
                | Self::StartSetup(_)
                | Self::ResumeSetup(_)
                | Self::RollbackSetup(_)
                | Self::DeviceHealth(_)
                | Self::DeviceHistory(_)
                | Self::SetPower(_)
                | Self::Maintain(_)
                | Self::QueueMobile(_)
                | Self::CorrectInventory { .. }
                | Self::SetInventoryPush { .. }
        )
    }
}

#[test]
fn old_approval_defaults_to_once() {
    let wire = serde_json::json!({"type":"approve","body":{"approval":"a","allow":true}});
    assert!(matches!(
        serde_json::from_value::<LocalRequest>(wire),
        Ok(LocalRequest::Approve {
            lifetime: ApprovalLifetime::Once,
            ..
        })
    ));
}
