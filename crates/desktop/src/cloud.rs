use crate::pages::SettingsTab;
use crate::sources::SettingsSources;
use orbist_protocol::cloud::{
    ApprovedPlan, ApprovedPrune, Capability, Category, Change, CloudView, ConflictChoice,
    ConflictResolution, Destination, HistoryPage, HistoryQuery, Id, InventoryEdit, Issuer,
    KitExport, MaintenanceRequest, MovePlan, NetworkMode, Preview, Profile, ProviderKind, Reason,
    RepoChoice, Resource, RestoreRequest, ScanMode, ScanRequest, SetupRequest, Side, SignInChoice,
    SyncConflicts, UnlockMethod, UnlockRequest, UpgradeChoice,
};
use orbist_protocol::{LocalReply, LocalRequest};
use std::collections::BTreeMap;

pub(crate) fn sign_in_enabled(view: &CloudView, choice: &SignInChoice) -> bool {
    orbist_trace::skip!("Read-only check of advertised sign-in support");
    let issuer = match choice {
        SignInChoice::Skip => return true,
        SignInChoice::GitHub => Issuer::GitHub,
        SignInChoice::Google => Issuer::Google,
    };
    view.sign_in
        .as_ref()
        .is_none_or(|apps| apps.contains(&issuer))
}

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
    Approve(Id, Id),
    ReviewRevoke(Id),
    Revoke(Id),
    Account,
    SignIn(SignInChoice),
    SetNetwork(NetworkMode),
    Select(ProviderKind),
    Review(String),
    Enable,
    Retry,
    ResumeMove(Id),
    RollbackMove(Id),
    Cleanup(ApprovedPrune),
    Upgrade(UpgradeChoice),
    ToggleCategory(Category),
    SetRetention(u32),
    ToggleSecret(Option<Id>),
    LoadConflicts,
    ChooseSide(Category, String, Side),
    ApplyConflicts,
    RequestKit,
    ToggleKitConsent,
    ExportKit,
    CopyKit,
    ClearKit,
    RetireKit,
    SelectLocked(Option<Id>),
    UnlockWithKit {
        workspace: Id,
        kit: String,
        isolated: bool,
    },
    UnlockWithDevice {
        workspace: Id,
        device: Id,
        challenge: Id,
    },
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
    pub revoking: Option<Id>,
    pub selected: Option<ProviderKind>,
    pub plan: Option<Change<MovePlan>>,
    pub preview: Option<Change<Preview>>,
    pub account: bool,
    pub advanced: bool,
    pub list: Option<Resource>,
    pub history: Option<HistoryPage>,
    pub steps: bool,
    pub conflicts: Option<SyncConflicts>,
    pub choices: BTreeMap<(Category, String), Side>,
    pub kit_request: Option<(Id, bool)>,
    pub exported_kit: Option<String>,
    pub unlock_target: Option<Id>,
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
                if (preview.workspace == view.workspace
                    || view.unlocked_workspaces.contains(&preview.workspace))
                    && Some((preview.revision, preview.confirmed_at)) == view.sync.last =>
            {
                self.preview = Some(Change::new(view, preview));
            }
            Ok(LocalReply::SyncConflicts(conflicts)) => {
                self.conflicts = Some(conflicts);
                self.choices.clear();
            }
            Ok(LocalReply::KitRequest(id)) => {
                self.kit_request = Some((id, false));
                self.exported_kit = None;
            }
            Ok(LocalReply::AccountKit(kit)) => {
                self.exported_kit = Some(kit);
                self.kit_request = None;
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
                self.unlock_target = None;
                if self.selected == Some(ProviderKind::OrbistManaged) {
                    self.apply(&Action::Select(ProviderKind::OrbistManaged), sources);
                }
            }
            Ok(LocalReply::Sync(sync)) => {
                self.selected = None;
                self.steps = false;
                if sync.stalled != Some(Reason::Conflict) {
                    self.conflicts = None;
                    self.choices.clear();
                }
            }
            Ok(LocalReply::Cloud(updated)) => {
                self.selected = None;
                self.steps = false;
                if updated.sync.stalled != Some(Reason::Conflict) {
                    self.conflicts = None;
                    self.choices.clear();
                }
            }
            Ok(LocalReply::Migration(_) | LocalReply::Done | LocalReply::Health(_)) => {
                self.selected = None;
                self.steps = false;
            }
            _ => self.message = Some(tr!("Request unavailable. Check access and try again.")),
        }
    }

    fn navigate(&mut self, action: &Action) -> bool {
        orbist_trace::skip!("Updates local UI navigation state before any service request");
        match action {
            Action::ReviewRevoke(id) => {
                self.revoking = Some(*id);
            }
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
            Action::ChooseSide(category, field, side) => {
                self.choices.insert((*category, field.clone()), *side);
            }
            Action::ToggleKitConsent => {
                if let Some((_, consent)) = &mut self.kit_request {
                    *consent = !*consent;
                }
            }
            Action::CopyKit => {}
            Action::ClearKit => {
                self.exported_kit = None;
                self.kit_request = None;
            }
            Action::SelectLocked(id) => {
                self.unlock_target = *id;
            }
            _ => return false,
        }
        true
    }
    fn review_destination(&mut self, view: &CloudView, value: &str) -> Option<LocalRequest> {
        orbist_trace::skip!("Destination input remains private");
        let kind = self.selected?;
        let Some(instance) = value.trim().parse().ok().and_then(|n| Id::new(n).ok()) else {
            self.message = Some(tr!("Enter a valid destination ID."));
            return None;
        };
        Some(plan(view, kind, instance))
    }

    fn maintenance_request(action: &Action, view: &CloudView) -> Option<LocalRequest> {
        orbist_trace::skip!("Builds machine requests without logging private inventory");
        Some(match action {
            Action::ResumeMove(id) => LocalRequest::ResumeMove(Change::new(view, *id)),
            Action::RollbackMove(id) => LocalRequest::RollbackMove(Change::new(view, *id)),
            Action::Cleanup(consent) => {
                LocalRequest::CleanupSource(Change::new(view, consent.clone()))
            }
            Action::Upgrade(choice) => {
                LocalRequest::UpgradeService(Change::new(view, choice.clone()))
            }
            Action::Start(device) => LocalRequest::StartSetup(Change::new(
                view,
                SetupRequest {
                    device: *device,
                    template: Id::default(),
                    profile: Profile::Restricted,
                },
            )),

            Action::Resume(id) => LocalRequest::ResumeSetup(Change::new(view, *id)),
            Action::Rollback(id) => LocalRequest::RollbackSetup(Change::new(view, *id)),
            Action::Maintain(device, act) => LocalRequest::Maintain(Change::new(
                view,
                MaintenanceRequest {
                    device: *device,
                    action: *act,
                },
            )),
            Action::Scan(mode) => LocalRequest::ScanMachine(Change::new(
                view,
                ScanRequest {
                    device: view.inventory.device,
                    mode: *mode,
                },
            )),
            Action::ForgetMemory(item) => LocalRequest::EditInventory(Change::new(
                view,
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
                LocalRequest::ConfigureInventory(Change::new(view, repo.clone()))
            }
            Action::PushOptIn(opt_in) => LocalRequest::SetInventoryPush {
                device: view.inventory.device,
                opt_in: *opt_in,
            },
            _ => return None,
        })
    }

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
            Action::Approve(device, challenge) => approve_device(&view, *device, *challenge),
            Action::Revoke(id) if self.revoking.take() == Some(*id) => {
                LocalRequest::RevokeDevice(Change::new(&view, *id))
            }
            Action::SignIn(choice) if !sign_in_enabled(&view, choice) => return,
            Action::SignIn(choice) => LocalRequest::SignIn(Change::new(&view, choice.clone())),
            Action::SetNetwork(mode) => LocalRequest::SetNetworkMode(Change::new(&view, *mode)),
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
                if view.provider_setup.iter().any(|setup| setup.kind == *kind) {
                    return;
                }
                let Some(instance) = saved_instance(&view, *kind) else {
                    return;
                };
                plan(&view, *kind, instance)
            }
            Action::Review(value) => {
                let Some(request) = self.review_destination(&view, value) else {
                    return;
                };
                request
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
            Action::ToggleCategory(_) | Action::SetRetention(_) | Action::ToggleSecret(_) => {
                let Some(req) = self.policy_request(action, &view) else {
                    return;
                };
                req
            }
            Action::LoadConflicts | Action::ApplyConflicts => {
                let Some(req) = self.conflict_request(action, &view) else {
                    return;
                };
                req
            }
            Action::RequestKit
            | Action::ExportKit
            | Action::RetireKit
            | Action::UnlockWithKit { .. }
            | Action::UnlockWithDevice { .. } => {
                let Some(req) = self.kit_or_unlock_request(action, &view) else {
                    return;
                };
                req
            }
            Action::Recover | Action::Confirm => {
                let Some(req) = self.restore_request(action, &view) else {
                    return;
                };
                req
            }
            _ => {
                let Some(request) = Self::maintenance_request(action, &view) else {
                    return;
                };
                request
            }
        };
        self.receive(request, &view, sources);
    }

    fn restore_request(&mut self, action: &Action, view: &CloudView) -> Option<LocalRequest> {
        orbist_trace::skip!("Builds restore preview or confirmation request without secret data");
        match action {
            Action::Recover => {
                let Some(proof) = view.proof else {
                    self.message = Some(tr!(
                        "Approve on a trusted device or unlock your recovery kit first."
                    ));
                    return None;
                };
                let copy = view
                    .sync
                    .last
                    .and_then(|(revision, _)| Id::new(revision).ok())?;
                Some(LocalRequest::PreviewRestore(Change::new(
                    view,
                    RestoreRequest { copy, proof },
                )))
            }
            Action::Confirm => {
                let preview = self.preview.take()?;
                Some(LocalRequest::ConfirmRestore(Change {
                    version: preview.version,
                    workspace: preview.workspace,
                    expected: preview.expected,
                    value: preview.value.id,
                }))
            }
            _ => None,
        }
    }

    fn has_conflicts(&self, view: &CloudView) -> bool {
        orbist_trace::skip!("Pure conflict hold check on current cloud view");
        view.sync.stalled == Some(Reason::Conflict)
            || self
                .conflicts
                .as_ref()
                .is_some_and(|c| !c.conflicts.is_empty())
    }

    fn policy_request(&mut self, action: &Action, view: &CloudView) -> Option<LocalRequest> {
        orbist_trace::skip!("Builds SetSync request; the service traces policy transitions");
        if self.has_conflicts(view) {
            self.message = Some(tr!("Resolve sync conflicts before changing sync settings."));
            return None;
        }
        let mut policy = view.sync.policy.clone();
        match action {
            Action::ToggleCategory(category) => {
                if *category == Category::RawEdits {
                    policy.edits = if policy.edits.is_some() {
                        None
                    } else {
                        Some(view.sync.destination)
                    };
                } else if !policy.excluded.remove(category) {
                    policy.excluded.insert(*category);
                }
            }
            Action::SetRetention(retention) => {
                policy.retention = *retention;
            }
            Action::ToggleSecret(recipient) => {
                policy.secrets = *recipient;
            }
            _ => return None,
        }
        Some(LocalRequest::SetSync(Change::new(view, policy)))
    }

    fn conflict_request(&mut self, action: &Action, view: &CloudView) -> Option<LocalRequest> {
        orbist_trace::skip!("Builds conflict load or resolve request without exposing values");
        match action {
            Action::LoadConflicts => Some(LocalRequest::SyncConflicts(view.workspace)),
            Action::ApplyConflicts => {
                let conflicts = self.conflicts.as_ref()?;
                if !conflicts
                    .conflicts
                    .iter()
                    .all(|c| self.choices.contains_key(&(c.category, c.field.clone())))
                {
                    self.message = Some(tr!("Choose a side for every conflict."));
                    return None;
                }
                let choices = conflicts
                    .conflicts
                    .iter()
                    .filter_map(|c| {
                        self.choices
                            .get(&(c.category, c.field.clone()))
                            .map(|&side| ConflictChoice {
                                category: c.category,
                                field: c.field.clone(),
                                side,
                            })
                    })
                    .collect();
                Some(LocalRequest::ResolveConflicts(Change::new(
                    view,
                    ConflictResolution { choices },
                )))
            }
            _ => None,
        }
    }

    fn kit_or_unlock_request(&mut self, action: &Action, view: &CloudView) -> Option<LocalRequest> {
        orbist_trace::skip!("Builds kit export or unlock request without tracing secret material");
        match action {
            Action::RequestKit => Some(LocalRequest::RequestKitExport(view.workspace)),
            Action::ExportKit => {
                let (request, kept_offline) = self.kit_request?;
                if !kept_offline {
                    self.message = Some(tr!("Confirm offline storage before exporting your kit."));
                    return None;
                }
                Some(LocalRequest::ExportAccountKit(Change::new(
                    view,
                    KitExport {
                        request,
                        kept_offline,
                    },
                )))
            }
            Action::RetireKit => Some(LocalRequest::RetireAccountKit(Change::new(view, true))),
            Action::UnlockWithKit {
                workspace,
                kit,
                isolated,
            } => Some(LocalRequest::UnlockWorkspace(Change::new(
                view,
                UnlockRequest {
                    workspace: *workspace,
                    method: if *isolated {
                        UnlockMethod::WorkspaceKit(kit.trim().to_owned())
                    } else {
                        UnlockMethod::AccountKit(kit.trim().to_owned())
                    },
                },
            ))),
            Action::UnlockWithDevice {
                workspace,
                device,
                challenge,
            } => Some(LocalRequest::UnlockWorkspace(Change::new(
                view,
                UnlockRequest {
                    workspace: *workspace,
                    method: UnlockMethod::DeviceApproval(orbist_protocol::cloud::DeviceApproval {
                        device: *device,
                        challenge: *challenge,
                    }),
                },
            ))),
            _ => None,
        }
    }
}

fn approve_device(view: &CloudView, device: Id, challenge: Id) -> LocalRequest {
    orbist_trace::skip!("Builds the device approval bound to the displayed revision");
    LocalRequest::ApproveDevice(Change::new(
        view,
        orbist_protocol::cloud::DeviceApproval { device, challenge },
    ))
}

fn saved_instance(view: &CloudView, kind: ProviderKind) -> Option<Id> {
    orbist_trace::skip!("Resolve a configured destination without exposing credentials");
    if kind == ProviderKind::Local
        || (kind == ProviderKind::OrbistManaged
            && !view.destinations.iter().any(|d| d.kind == kind))
    {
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
