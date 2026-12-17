use orbist_cloud::{self as cloud, Provider};
use orbist_engine::personal_cloud::DEFAULT_CATEGORIES;
use orbist_fleet::Coordinator;
use orbist_protocol::{
    Access, LocalReply as Reply, LocalRequest as Request, Role,
    cloud::{
        Action, ApprovedPlan, ApprovedPrune, Capability, Category, Change, CloudView, Decision,
        Destination, Effective, HealthView, HistoryPage, HistoryQuery, Id, IdentityView, Issuer,
        MovePlan, MoveStatus, Phase, PolicyChange, Preview, ProviderKind, RepoChoice, Resource,
        RestoreRequest, RouteChange, ScanMode, SessionView, SignInChoice, SyncState, UpgradeChoice,
        Usage, VERSION,
    },
};
use orbist_store::{Change as Write, Record, Scope};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub(crate) const PREFIX: &str = "personal-cloud/";
const STATE: &str = "personal-cloud/state";
type Result<T> = std::result::Result<T, &'static str>;

mod account;
#[cfg(test)]
mod account_tests;
mod inventory;
mod machine;
mod mobile;
pub(crate) mod oidc;
#[cfg(test)]
mod production_tests;
mod relay;
mod vault;
use orbist_engine::inventory::{GitInventory, MachineAdapter, MachineScanner, SanitizedValue};
use orbist_mobile::outbox::{Authority, Challenge, Outbox};
use std::collections::BTreeMap;
mod migration;
pub mod recovery;
use orbist_engine::personal_cloud::Sync;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Runtime {
    pub host: Option<
        std::sync::Arc<dyn orbist_engine::inventory::host::HostSource + Send + std::marker::Sync>,
    >,
    pub setup_grants: BTreeMap<Id, orbist_engine::setup::SetupGrants>,
    pub conflicts: BTreeMap<Id, (u64, BTreeMap<Id, PolicyChange>)>,
    pub upgrade: Option<(Destination, Id, Box<dyn cloud::UpgradeHost + Send>)>,
    pub inventory: Option<(MachineScanner, Box<dyn MachineAdapter + Send>)>,
    pub repositories: Vec<(RepoChoice, GitInventory)>,
    pub corrections: BTreeMap<Id, SanitizedValue>,
    pub mobile: Option<(Authority, u64)>,
    pub challenges: BTreeMap<Id, (Id, Challenge)>,
    pub phones: BTreeMap<Id, Outbox>,
    pub mobile_devices: BTreeMap<Id, String>,
    pub recovery: Option<recovery::Unlocked>,
    pub providers: Vec<(cloud::Service, cloud::Store)>,
    pub ledger: Option<cloud::Ledger>,
    pub login: Option<Box<dyn cloud::OidcClient + Send>>,
    pub sync: Option<(Sync, cloud::Custody, PathBuf)>,
    pub vault: Option<vault::Vault>,
    pub members: Vec<vault::Member>,
    pub kit_requests: std::collections::BTreeSet<Id>,
    pub relay_registry: Option<cloud::RelayRegistry>,
    pub relay_passthrough: cloud::RelayPassthrough,
    pub relay_cursors: cloud::CursorTracker,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Caller {
    name: String,
    role: Option<Role>,
}

const REFUSED: &str = "This device may not do that";

pub(crate) fn permits(role: Role, request: &Request) -> bool {
    match request {
        Request::Keyed { request, .. } => permits(role, request),
        Request::DeviceHealth(_) | Request::DeviceHistory(_) => true,
        Request::CloudStatus(_)
        | Request::PlanCloud(_)
        | Request::RetrySync(_)
        | Request::ResolveSync(_)
        | Request::SyncConflicts(_)
        | Request::ResolveConflicts(_) => role.access() == Access::Work,
        _ => false,
    }
}

impl Caller {
    #[must_use]
    pub(crate) fn owner() -> Self {
        Self {
            name: "owner".into(),
            role: None,
        }
    }

    #[must_use]
    pub(crate) fn remote(fingerprint: &str, role: Role) -> Self {
        let digest = Sha256::digest(fingerprint.as_bytes());
        let mut name = if role == Role::Phone {
            String::from("phone-")
        } else {
            String::from("desktop-")
        };
        name.extend(digest[..12].iter().map(|byte| format!("{byte:02x}")));
        Self {
            name,
            role: Some(role),
        }
    }

    pub(super) const fn origin(&self) -> &'static str {
        orbist_trace::skip!("This maps the caller to a safe label for service.request");
        match self.role {
            None => "local",
            Some(Role::Phone) => "phone",
            Some(_) => "desktop",
        }
    }

    fn permits(&self, request: &Request) -> bool {
        self.role.is_none_or(|role| permits(role, request))
    }

    #[cfg(test)]
    pub(crate) fn named(name: &str) -> Result<Self> {
        if (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            Ok(Self {
                name: name.into(),
                role: None,
            })
        } else {
            Err("Unknown caller")
        }
    }
}

fn effective(runtime: &Runtime, routes: &RouteChange) -> Vec<Effective> {
    Capability::ALL
        .into_iter()
        .zip(cloud::Capability::ALL)
        .map(|(capability, kind)| {
            let route = routes.overrides.get(&capability);
            let destination = route.copied().unwrap_or(routes.primary);
            let fallback = cloud::Service::new(destination);
            let service = runtime.provider(destination).map_or(&fallback, |p| &p.0);
            let offer = service.offer(kind);
            let held = runtime.managed_limits(destination);
            Effective {
                capability,
                destination,
                inherited: route.is_none(),
                scopes: offer.scopes,
                limits: held
                    .unwrap_or(offer.limits)
                    .into_iter()
                    .map(|l| Usage {
                        resource: l.resource,
                        used: l.used,
                        limit: l.limit,
                        reset: l.reset.map(|month| format!("{month:?}")),
                    })
                    .collect(),
                status: offer.status,
            }
        })
        .collect()
}

fn initial() -> CloudView {
    let routes = RouteChange::default();
    let state = orbist_engine::personal_cloud::Sync::new(routes.primary, Id::default()).status();
    CloudView {
        version: VERSION,
        routes,
        sync: SyncState {
            categories: DEFAULT_CATEGORIES.to_vec(),
            destination: state.destination,
            ..SyncState::default()
        },
        ..CloudView::default()
    }
}

fn load(records: &[Record]) -> Result<CloudView> {
    let Some(record) = records.iter().find(|r| r.key == STATE) else {
        return Ok(initial());
    };
    let view: CloudView = serde_json::from_value(record.value.clone())
        .map_err(|_| "Cannot read saved cloud settings")?;
    if view.version != VERSION || view.workspace != Id::default() {
        return Err("Update Orbist before changing cloud settings");
    }
    Ok(view)
}

fn checked<'a, T>(view: &CloudView, change: &'a Change<T>) -> Result<&'a T> {
    if change.version != VERSION {
        return Err("Update Orbist before changing cloud settings");
    }
    if change.workspace != view.workspace {
        return Err("Workspace unavailable");
    }
    if change.expected != view.revision {
        return Err("Settings changed. Review the current revision");
    }
    Ok(&change.value)
}

fn digest(value: &impl Serialize) -> Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(value).map_err(|_| "Invalid request")?).into())
}

fn plan(runtime: &Runtime, view: &CloudView, routes: &RouteChange) -> Result<MovePlan> {
    if routes
        .overrides
        .values()
        .chain([&routes.primary])
        .any(|d| d.instance != Id::default() && runtime.provider(*d).is_none())
    {
        return Err("Unknown destination");
    }
    let offered = effective(runtime, routes);
    let hash = digest(&(view.workspace, view.revision, routes, &offered))?;
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&hash[..8]);
    let id = Id::new(u64::from_le_bytes(bytes) >> 1).map_err(|_| "Invalid plan")?;
    let changed = offered
        .into_iter()
        .filter(|next| !view.effective.contains(next))
        .collect();
    let categories = view
        .sync
        .categories
        .iter()
        .copied()
        .filter(|c| *c != Category::RawEdits || view.sync.policy.edits == Some(routes.primary))
        .collect();
    Ok(MovePlan {
        id,
        routes: routes.clone(),
        changed,
        categories,
    })
}

fn device(view: &CloudView, id: Id) -> Result<&HealthView> {
    view.health
        .iter()
        .find(|d| d.device == id)
        .ok_or("Device unavailable")
}

fn history(home: &mut Coordinator, view: &CloudView, query: &HistoryQuery) -> Result<Reply> {
    device(view, query.device)?;
    if !(1..=100).contains(&query.limit) {
        return Err("Request between 1 and 100 entries");
    }
    let mut sessions = view
        .sessions
        .iter()
        .rev()
        .filter(|s| s.request.device == query.device)
        .skip(query.offset as usize);
    let page = sessions
        .by_ref()
        .take(query.limit as usize)
        .cloned()
        .collect();
    let entries = machine::entries(home, view, query.device)?;
    let next = query
        .offset
        .checked_add(query.limit)
        .filter(|n| sessions.next().is_some() || entries.len() > *n as usize);
    Ok(Reply::History(HistoryPage {
        device: query.device,
        entries: entries
            .into_iter()
            .skip(query.offset as usize)
            .take(query.limit as usize)
            .collect(),
        sessions: page,
        next,
    }))
}

fn put(key: String, revision: u64, value: &impl Serialize) -> Result<Write> {
    Ok(Write::Put(Record {
        scope: Scope::Engine,
        key,
        updated_at: revision,
        value: serde_json::to_value(value).map_err(|_| "Cannot save change")?,
    }))
}

impl Runtime {
    fn provider(&self, d: Destination) -> Option<&(cloud::Service, cloud::Store)> {
        self.providers.iter().find(|(p, _)| p.destination() == d)
    }

    pub(crate) fn read(&self, home: &mut Coordinator) -> Result<CloudView> {
        let records = home
            .records(Scope::Engine)
            .map_err(|_| "Cannot read workspace")?;
        let mut view = load(&records)?;
        view.proof = self.recovery.as_ref().map(recovery::Unlocked::proof);
        view.destinations = self
            .providers
            .iter()
            .map(|(provider, _)| provider.destination())
            .collect();
        view.effective = effective(self, &view.routes);
        if let Some((sync, _, _)) = &self.sync {
            let state = sync.status();
            if state.destination == view.sync.destination {
                view.sync.pending = state.pending;
                view.sync.stalled = state.stalled;
                view.sync.last = state.last;
                view.sync.retry_at = state.retry_at;
            }
        }
        machine::refresh(home, &mut view)?;
        Ok(view)
    }

    pub(super) fn sample_health(&self, home: &mut Coordinator, running_agents: usize) {
        if let Err(reason) = machine::ingest(home, self.host().as_ref(), running_agents) {
            orbist_trace::event!("machine.health_error");
            eprintln!("Cannot record device health. {reason}");
        }
    }

    pub(in crate::service) fn sync_remote_health(&self, home: &mut Coordinator) {
        orbist_trace::skip!("Ingests remote health reports and settles maintenance controls");
        for (node, report) in home.take_health_reports() {
            if let Err(reason) = machine::ingest_remote(home, &node, &report) {
                eprintln!("Cannot record remote health for {}: {reason}", node.0);
            }
        }
        let verified_now = crate::view::millis();
        let workers: Vec<_> = home
            .member_nodes()
            .filter(|node| *node != &home.identity().node_key)
            .cloned()
            .collect();
        for node in workers {
            if let Err(reason) = machine::settle_remote_maintenance(home, &node) {
                eprintln!("Cannot settle remote maintenance for {}: {reason}", node.0);
            }
            let online = home
                .status(&node, home.now())
                .is_some_and(|status| status.liveness == orbist_fleet::Liveness::Online);
            if online {
                drop(
                    orbist_engine::desktop::fleet::config::record_worker_revision(
                        home,
                        &node,
                        None,
                        Some(verified_now),
                    ),
                );
            }
        }
    }

    pub(super) fn host(
        &self,
    ) -> std::sync::Arc<dyn orbist_engine::inventory::host::HostSource + Send + std::marker::Sync>
    {
        self.host
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(orbist_engine::inventory::host::System))
    }

    pub(super) fn handle(
        &mut self,
        home: &mut Coordinator,
        request: &Request,
        data: &Path,
        caller: &Caller,
    ) -> Reply {
        if !caller.permits(request) {
            return Reply::Refused {
                reason: REFUSED.into(),
            };
        }
        self.dispatch(home, request, data, caller)
            .unwrap_or_else(|reason| Reply::Refused {
                reason: reason.into(),
            })
    }

    fn dispatch(
        &mut self,
        home: &mut Coordinator,
        outer: &Request,
        data: &Path,
        caller: &Caller,
    ) -> Result<Reply> {
        orbist_trace::skip!(
            "Per-request cloud dispatch; the relay and provider handlers trace their transitions"
        );
        let records = home
            .records(Scope::Engine)
            .map_err(|_| "Cannot read workspace")?;
        let mut view = self.read(home)?;
        let (key, request) = match outer {
            Request::Keyed { key, request } => (Some(key), request.as_ref()),
            _ => (None, outer),
        };
        match request {
            Request::CloudStatus(workspace) if *workspace == view.workspace => {
                if caller.role.is_some() {
                    view.proof = None;
                }
                return Ok(Reply::Cloud(Box::new(view)));
            }
            Request::PlanCloud(change) => {
                return plan(self, &view, checked(&view, change)?).map(Reply::CloudPlan);
            }
            Request::PreviewRestore(change) => {
                return self
                    .recovery
                    .as_mut()
                    .ok_or("Unlock a verified copy first")?
                    .preview(&view, checked(&view, change)?);
            }
            Request::SyncConflicts(workspace) if *workspace == view.workspace => {
                return self.sync_conflicts(&view);
            }
            Request::CloudStatus(_) | Request::SyncConflicts(_) => {
                return Err("Workspace unavailable");
            }
            Request::DeviceHealth(id) => return device(&view, *id).cloned().map(Reply::Health),
            Request::DeviceHistory(query) => return history(home, &view, query),
            _ => {}
        }
        match request {
            Request::SetPower(_) => return Err("Power controls are unavailable"),
            Request::Maintain(change) => {
                if matches!(change.value.action, Action::Sleep | Action::Wake) {
                    return Err("Power controls are unavailable");
                }
                device(&view, change.value.device)?;
            }
            Request::StartSetup(change) => {
                device(&view, change.value.device)?;
            }
            _ => {}
        }
        let key = key.ok_or("Send a keyed operation")?;
        if !(1..=128).contains(&key.len())
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./:".contains(&b))
        {
            return Err("Invalid operation id");
        }
        let receipt = format!("{PREFIX}{}/{key}", caller.name);
        let input = digest(request)?;
        if let Some(record) = records.iter().find(|r| r.key == receipt) {
            let (prior, reply): ([u8; 32], Reply) = serde_json::from_value(record.value.clone())
                .map_err(|_| "Cannot read operation receipt")?;
            if prior != input {
                return Err("Operation id reused with different inputs");
            }
            return Ok(reply);
        }
        let reply = self.mutate(home, &mut view, request, data)?;
        view.proof = None;
        view.revision = view.revision.checked_add(1).ok_or("Revision exhausted")?;
        let changes = [
            put(STATE.into(), view.revision, &view)?,
            put(receipt, view.revision, &(input, &reply))?,
        ];
        super::crash_point();
        home.commit_with(None, &changes)
            .map_err(|_| "Cannot save cloud settings. Retry this operation")?;
        Ok(reply)
    }

    fn mutate(
        &mut self,
        home: &mut Coordinator,
        view: &mut CloudView,
        request: &Request,
        data: &Path,
    ) -> Result<Reply> {
        orbist_trace::skip!(
            "Applies a cloud mutation whose specific transitions are traced by their handlers"
        );
        match request {
            Request::SignIn(_) | Request::SetSync(_) | Request::RetrySync(_) => {
                self.configure(view, request)
            }
            Request::ApplyCloud(change) => self.apply(home, view, checked(view, change)?),
            Request::StartSetup(_)
            | Request::ResumeSetup(_)
            | Request::RollbackSetup(_)
            | Request::Maintain(_) => machine::change(self, home, view, request, data),
            Request::ScanMachine(_)
            | Request::ConfigureInventory(_)
            | Request::EditInventory(_)
            | Request::CorrectInventory { .. }
            | Request::SetInventoryPush { .. } => self.inventory_change(home, view, request, data),
            Request::ResumeMove(change) | Request::RollbackMove(change) => self.resume(
                home,
                view,
                *checked(view, change)?,
                matches!(request, Request::RollbackMove(_)),
            ),
            Request::CleanupSource(change) => self.cleanup(home, view, checked(view, change)?),
            Request::UpgradeService(change) => {
                if !ProviderKind::SELF_HOSTED.contains(&view.routes.primary.kind) {
                    return Err("Connect a self-hosted service first");
                }
                view.pinned = match checked(view, change)? {
                    UpgradeChoice::Automatic => false,
                    UpgradeChoice::Pin => true,
                    UpgradeChoice::Confirm(id) => {
                        let (destination, choice, host) = self
                            .upgrade
                            .as_mut()
                            .ok_or("Review the current upgrade first")?;
                        if destination != &view.routes.primary || choice != id {
                            return Err("Review the current upgrade first");
                        }
                        let (provider, _) = self
                            .providers
                            .iter()
                            .find(|(p, _)| p.destination() == *destination)
                            .ok_or("Reconnect the service")?;
                        provider
                            .upgrade(
                                host.as_mut(),
                                cloud::Compatibility::Breaking { confirmed: true },
                            )
                            .map_err(|_| "Upgrade failed. Check service backup and health")?;
                        false
                    }
                };
                Ok(Reply::Done)
            }
            Request::ApproveDevice(_) | Request::RevokeDevice(_) | Request::QueueMobile(_) => {
                self.mobile_change(home, view, request)
            }
            Request::ResolveSync(change) => {
                let resolution = checked(view, change)?;
                let policy = self
                    .conflicts
                    .get(&resolution.conflict)
                    .filter(|(revision, _)| *revision == view.revision)
                    .and_then(|(_, choices)| choices.get(&resolution.choice))
                    .ok_or("No matching conflict to resolve")?;
                if policy.edits != view.sync.policy.edits
                    || policy.secrets != view.sync.policy.secrets
                {
                    return Err("Review grants separately before resolving this conflict");
                }
                self.configure(view, &Request::SetSync(Change::new(view, policy.clone())))
            }
            Request::ResolveConflicts(change) => {
                let resolution = checked(view, change)?;
                self.resolve_conflicts(view, resolution)
            }
            Request::ConfirmRestore(change) => self
                .recovery
                .as_mut()
                .ok_or("Preview a verified copy again")?
                .confirm(view, *checked(view, change)?),
            _ => Err("Unsupported cloud request"),
        }
    }

    fn configure(&mut self, view: &mut CloudView, request: &Request) -> Result<Reply> {
        orbist_trace::skip!("Cloud requests are traced at dispatch without identity data");
        match request {
            Request::SignIn(change) => {
                let choice = checked(view, change)?;
                view.identity = match choice {
                    SignInChoice::Skip => IdentityView {
                        skipped: true,
                        ..IdentityView::default()
                    },
                    SignInChoice::GitHub | SignInChoice::Google => {
                        let issuer = if *choice == SignInChoice::GitHub {
                            Issuer::GitHub
                        } else {
                            Issuer::Google
                        };
                        let login = self
                            .login
                            .as_deref()
                            .ok_or("Connect the selected sign-in provider on a trusted screen")?;
                        let audience = login.audience(issuer);
                        let discovered = cloud::Profile::default()
                            .sign_in(
                                cloud::SignIn::Provider(issuer),
                                login,
                                audience.as_deref().unwrap_or("orbist"),
                                crate::view::millis() / 1000,
                            )
                            .map_err(|_| "Sign-in could not be verified")?
                            .ok_or("No verified account")?;
                        IdentityView {
                            skipped: false,
                            issuer: Some(issuer),
                            subject: Some(discovered.subject.subject),
                            display_name: Some(discovered.display_name),
                            locked: discovered.locked,
                        }
                    }
                };
                Ok(Reply::Identity(view.identity.clone()))
            }
            Request::SetSync(change) => {
                let policy = checked(view, change)?;
                if policy.retention == 0 {
                    return Err("Keep at least the last verified copy");
                }
                if policy.secrets.is_some() {
                    return Err("Authorize a vault recipient first");
                }
                if policy.edits.is_some_and(|d| d != view.sync.destination) {
                    return Err("Confirm the current backup destination");
                }
                let edits = policy.edits.map(|_| Category::RawEdits);
                view.sync.categories = DEFAULT_CATEGORIES
                    .into_iter()
                    .chain(edits)
                    .filter(|c| !policy.excluded.contains(c))
                    .collect();
                view.sync.policy.clone_from(policy);
                Ok(Reply::Sync(view.sync.clone()))
            }
            Request::RetrySync(change) => {
                if *checked(view, change)? != view.sync.destination {
                    return Err("Destination unavailable");
                }
                self.retry_sync(view)
            }
            _ => Err("Unknown configuration request"),
        }
    }
}
