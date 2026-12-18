use crate::pages::SettingsTab;
use crate::sources::SettingsSources;
use orbist_protocol::cloud::{
    ApprovedPlan, Capability, Change, CloudView, Destination, HistoryPage, HistoryQuery, Id,
    InventoryEdit, MaintenanceRequest, MovePlan, Preview, Profile, ProviderKind, RepoChoice,
    Resource, RestoreRequest, ScanMode, ScanRequest, SetupRequest, SignInChoice,
};
use orbist_protocol::{LocalReply, LocalRequest};

#[derive(Default)]
pub struct Details {
    pub workspace: Option<String>,
    pub reference: bool,
    pub destinations: Vec<(ProviderKind, String)>,
    pub lists: Vec<(Resource, Vec<String>)>,
    pub samples: Vec<(Id, Sample)>,
    pub devices: Vec<(String, Id)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Account,
    SignIn(SignInChoice),
    Select(ProviderKind),
    Review(String),
    Enable,
    Retry,
    Recover,
    Confirm,
    Cancel,
    Advanced,
    Reset(Capability),
    List(Resource),
    Steps,
    Resume(Id),
    Rollback(Id),
    Start(Id),
    Maintain(Id, orbist_protocol::cloud::Action),
    PromptMaintain(Id, orbist_protocol::cloud::Action),
    ConfirmMaintain,
    CancelMaintain,
    Scan(ScanMode),
    ForgetMemory(Id),
    CorrectMemory(Id, String),
    ChooseRepo(RepoChoice),
    PushOptIn(bool),
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub selected: Option<ProviderKind>,
    pub plan: Option<Change<MovePlan>>,
    pub preview: Option<Change<Preview>>,
    pub account: bool,
    pub advanced: bool,
    pub list: Option<Resource>,
    pub history: Option<HistoryPage>,
    pub steps: bool,
    pub message: Option<&'static str>,
    pub pending_maintenance: Option<(Id, orbist_protocol::cloud::Action)>,
    pub last_maintenance: Option<String>,
}

impl State {
    pub fn open(&mut self, tab: SettingsTab, sources: &dyn SettingsSources) {
        *self = Self::default();
        if let SettingsTab::DeviceHealth(index) | SettingsTab::MachineSetup(index) = tab
            && let Some(device) = device_id(sources, index)
            && let Ok(LocalReply::History(page)) =
                sources.cloud_request(LocalRequest::DeviceHistory(HistoryQuery {
                    device,
                    offset: 0,
                    limit: 20,
                }))
            && page.device == device
        {
            self.history = Some(page);
        }
    }
    fn receive(&mut self, request: LocalRequest, view: &CloudView, sources: &dyn SettingsSources) {
        orbist_trace::skip!("The service records the operation without exposing account details");
        match sources.cloud_request(request) {
            Ok(LocalReply::CloudPlan(plan)) => self.plan = Some(Change::new(view, plan)),
            Ok(LocalReply::RecoveryPreview(preview))
                if preview.workspace == view.workspace
                    && Some((preview.revision, preview.confirmed_at)) == view.sync.last =>
            {
                self.preview = Some(Change::new(view, preview));
            }
            Ok(LocalReply::Setup(session)) => {
                if let Some(history) = &mut self.history
                    && history.device == session.request.device
                {
                    history.sessions.retain(|s| s.id != session.id);
                    history.sessions.insert(0, session);
                }
            }
            Ok(LocalReply::Maintenance(decision)) => {
                self.pending_maintenance = None;
                self.last_maintenance = Some(decision.reason);
                if let Some(history) = &self.history
                    && let Ok(LocalReply::History(page)) =
                        sources.cloud_request(LocalRequest::DeviceHistory(HistoryQuery {
                            device: history.device,
                            offset: 0,
                            limit: 20,
                        }))
                {
                    self.history = Some(page);
                }
            }
            Ok(LocalReply::Inventory(_)) => {
                self.message = None;
            }
            Ok(LocalReply::Restored(_)) => self.message = Some(tr!("Workspace restored")),
            Ok(LocalReply::Pending(_)) => {
                self.selected = None;
                self.message = Some(tr!("Waiting for confirmation"));
            }
            Ok(LocalReply::Identity(identity)) if identity.issuer.is_none() => {
                *self = Self::default();
            }
            Ok(LocalReply::Identity(_)) => {
                self.account = false;
                if self.selected == Some(ProviderKind::OrbistManaged) {
                    self.apply(&Action::Select(ProviderKind::OrbistManaged), sources);
                }
            }
            Ok(
                LocalReply::Cloud(_)
                | LocalReply::Migration(_)
                | LocalReply::Done
                | LocalReply::Sync(_)
                | LocalReply::Health(_),
            ) => {
                self.selected = None;
                self.steps = false;
            }
            _ => self.message = Some(tr!("Request unavailable. Check access and try again.")),
        }
    }

    fn navigate(&mut self, action: &Action) -> bool {
        orbist_trace::skip!("Updates local UI navigation state before any service request");
        match action {
            Action::Cancel => {
                *self = Self::default();
            }
            Action::Account => {
                self.account = true;
            }
            Action::Advanced => {
                self.advanced = !self.advanced;
            }
            Action::List(resource) => {
                self.list = (self.list != Some(*resource)).then_some(*resource);
            }
            Action::Steps => {
                self.steps = true;
            }
            Action::PromptMaintain(device, act) => {
                self.pending_maintenance = Some((*device, *act));
            }
            Action::CancelMaintain => {
                self.pending_maintenance = None;
            }
            _ => return false,
        }
        true
    }
    #[allow(clippy::too_many_lines)]
    pub fn apply(&mut self, action: &Action, sources: &dyn SettingsSources) {
        orbist_trace::skip!("Cloud actions contain private inputs. The service traces requests.");
        self.message = None;
        if let Action::ConfirmMaintain = action {
            if let Some((device, act)) = self.pending_maintenance.take() {
                self.apply(&Action::Maintain(device, act), sources);
            }
            return;
        }
        if self.navigate(action) {
            return;
        }
        let Some(view) = sources.cloud() else {
            self.message = Some(tr!("Service unavailable"));
            return;
        };
        let request = match action {
            Action::Start(device) => LocalRequest::StartSetup(Change::new(
                &view,
                SetupRequest {
                    device: *device,
                    template: Id::default(),
                    profile: Profile::Restricted,
                },
            )),

            Action::Resume(id) => LocalRequest::ResumeSetup(Change::new(&view, *id)),
            Action::Rollback(id) => LocalRequest::RollbackSetup(Change::new(&view, *id)),
            Action::Maintain(device, act) => LocalRequest::Maintain(Change::new(
                &view,
                MaintenanceRequest {
                    device: *device,
                    action: *act,
                },
            )),
            Action::Scan(mode) => LocalRequest::ScanMachine(Change::new(
                &view,
                ScanRequest {
                    device: view.inventory.device,
                    mode: *mode,
                },
            )),
            Action::ForgetMemory(item) => LocalRequest::EditInventory(Change::new(
                &view,
                InventoryEdit {
                    device: view.inventory.device,
                    item: *item,
                    correction: None,
                },
            )),
            Action::CorrectMemory(item, value) => LocalRequest::CorrectInventory {
                device: view.inventory.device,
                item: *item,
                value: value.clone(),
            },
            Action::ChooseRepo(repo) => {
                LocalRequest::ConfigureInventory(Change::new(&view, repo.clone()))
            }
            Action::PushOptIn(opt_in) => LocalRequest::SetInventoryPush {
                device: view.inventory.device,
                opt_in: *opt_in,
            },
            Action::SignIn(choice) => LocalRequest::SignIn(Change::new(&view, choice.clone())),
            Action::Select(kind) => {
                *self = Self::default();
                if *kind == view.routes.primary.kind {
                    return;
                }
                self.selected = Some(*kind);
                if *kind == ProviderKind::OrbistManaged && view.identity.issuer.is_none() {
                    self.account = true;
                    return;
                }
                let Some(instance) = saved_instance(&view, *kind) else {
                    return;
                };
                plan(&view, *kind, instance)
            }
            Action::Review(value) => {
                let Some(kind) = self.selected else { return };
                let Some(instance) = value.trim().parse().ok().and_then(|n| Id::new(n).ok()) else {
                    self.message = Some(tr!("Enter a valid destination ID."));
                    return;
                };
                plan(&view, kind, instance)
            }
            Action::Reset(capability) => {
                let mut routes = view.routes.clone();
                routes.overrides.remove(capability);
                self.plan = None;
                LocalRequest::PlanCloud(Change::new(&view, routes))
            }
            Action::Enable => {
                let Some(plan) = self.plan.take() else { return };
                LocalRequest::ApplyCloud(Change {
                    version: plan.version,
                    workspace: plan.workspace,
                    expected: plan.expected,
                    value: ApprovedPlan {
                        id: plan.value.id,
                        routes: plan.value.routes,
                    },
                })
            }
            Action::Retry => LocalRequest::RetrySync(Change::new(&view, view.sync.destination)),
            Action::Recover => {
                let Some(proof) = view.proof else {
                    self.message = Some(tr!(
                        "Approve on a trusted device or unlock your recovery kit first."
                    ));
                    return;
                };
                let Some(copy) = view
                    .sync
                    .last
                    .and_then(|(revision, _)| Id::new(revision).ok())
                else {
                    return;
                };
                LocalRequest::PreviewRestore(Change::new(&view, RestoreRequest { copy, proof }))
            }
            Action::Confirm => {
                let Some(preview) = self.preview.take() else {
                    return;
                };
                LocalRequest::ConfirmRestore(Change {
                    version: preview.version,
                    workspace: preview.workspace,
                    expected: preview.expected,
                    value: preview.value.id,
                })
            }
            _ => return,
        };
        self.receive(request, &view, sources);
    }
}

fn saved_instance(view: &CloudView, kind: ProviderKind) -> Option<Id> {
    if !ProviderKind::SELF_HOSTED.contains(&kind) {
        return Some(Id::default());
    }
    let mut saved = view.destinations.iter().filter(|d| d.kind == kind);
    let first = saved.next()?;
    saved.next().is_none().then_some(first.instance)
}

fn plan(view: &CloudView, kind: ProviderKind, instance: Id) -> LocalRequest {
    let mut routes = view.routes.clone();
    routes.primary = Destination { kind, instance };
    LocalRequest::PlanCloud(Change::new(view, routes))
}

pub(crate) fn device_id(sources: &dyn SettingsSources, index: usize) -> Option<Id> {
    orbist_trace::skip!("Maps a device row to its cloud ID without performing an action");
    let details = sources.cloud_details();
    if details.devices.is_empty() {
        return (index == 0).then(Id::default);
    }
    let board = sources.devices();
    let device = board.devices.get(index)?;
    let key = device.node.as_ref().map_or(&device.name, |node| &node.0);
    details
        .devices
        .into_iter()
        .find_map(|(name, id)| (&name == key).then_some(id))
}

pub struct Sample {
    pub connection: &'static str,
    pub revision: u64,
    pub memory_gb: u64,
    pub agents: u32,
    pub builds: u32,
    pub sign_in: bool,
    pub phrase: &'static str,
}

pub(crate) fn event(entry: &str) -> String {
    entry
        .split(" · ")
        .map(|item| {
            if let Some(value) = item.strip_suffix("% battery") {
                return tr!("{value}% battery", value = value);
            }
            if let Some(value) = item.strip_suffix(" MiB free") {
                return tr!("{free} MiB free", free = value);
            }
            if let Some(value) = item.strip_prefix("revision ") {
                return tr!("rev {n}", n = value);
            }
            if let Some(value) = item
                .strip_prefix("Deferred(")
                .and_then(|s| s.strip_suffix(')'))
            {
                return tr!("Deferred · {reason}", reason = crate::locale::shown(value));
            }
            if let Some(value) = item
                .strip_prefix("LimitConcurrency(")
                .and_then(|s| s.strip_suffix(')'))
            {
                return tr!("Limit concurrency to {n}", n = value);
            }
            if let Some((bytes, failed)) = item
                .strip_prefix("Reclaimed { bytes: ")
                .and_then(|s| s.strip_suffix(" }"))
                .and_then(|s| s.split_once(", failed: "))
            {
                return tr!(
                    "{bytes} bytes reclaimed · {failed} failed",
                    bytes = bytes,
                    failed = failed
                );
            }
            if item.starts_with("Held(") {
                return tr!("Waiting for approval on the target computer").to_owned();
            }
            if item.starts_with("Failed(") {
                return tr!("Setup failed").to_owned();
            }
            if let Ok(timestamp) = item.parse::<i64>()
                && let Ok(ts) = jiff::Timestamp::from_second(timestamp)
            {
                return ts.strftime(tr!("%F %R UTC")).to_string();
            }
            crate::locale::shown(item).to_owned()
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(crate) fn needs_login(
    session: &orbist_protocol::cloud::SessionView,
    sample: Option<&Sample>,
) -> bool {
    sample.is_some_and(|s| s.sign_in)
        || session
            .steps
            .iter()
            .any(|step| step.starts_with("target-login") && step.contains("Held("))
}
