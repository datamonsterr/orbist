use orbist_cloud::{self as cloud, Provider};
use orbist_engine::personal_cloud::DEFAULT_CATEGORIES;
use orbist_fleet::Coordinator;
use orbist_protocol::{LocalReply as Reply, LocalRequest as Request, cloud::*};
use orbist_store::{Change as Write, Record, Scope};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub(crate) const PREFIX: &str = "personal-cloud/";
const STATE: &str = "personal-cloud/state";
type Result<T> = std::result::Result<T, &'static str>;

fn effective(routes: &RouteChange) -> Vec<Effective> {
    Capability::ALL
        .into_iter()
        .zip(cloud::Capability::ALL)
        .map(|(capability, kind)| {
            let route = routes.overrides.get(&capability);
            let destination = route.copied().unwrap_or(routes.primary);
            let service = cloud::Service::new(destination);
            let offer = service.offer(kind);
            Effective {
                capability,
                destination,
                inherited: route.is_none(),
                scopes: offer.scopes,
                limits: offer
                    .limits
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
        effective: effective(&routes),
        routes,
        sync: SyncState {
            categories: DEFAULT_CATEGORIES.to_vec(),
            destination: state.destination,
            ..SyncState::default()
        },
        health: vec![HealthView {
            stale: true,
            power: "Unknown".into(),
            recommendation: "Waiting for a fresh host reading".into(),
            ..HealthView::default()
        }],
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

pub(crate) fn read(home: &Coordinator) -> Result<CloudView> {
    load(
        &home
            .records(Scope::Engine)
            .map_err(|_| "Cannot read workspace")?,
    )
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

fn plan(view: &CloudView, routes: &RouteChange) -> Result<MovePlan> {
    if routes
        .overrides
        .values()
        .chain([&routes.primary])
        .any(|d| d.instance != Id::default())
    {
        return Err("Unknown destination");
    }
    let hash = digest(&(view.workspace, view.revision, routes))?;
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&hash[..8]);
    let id = Id::new(u64::from_le_bytes(bytes) >> 1).map_err(|_| "Invalid plan")?;
    let changed = effective(routes)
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

fn history(view: &CloudView, query: &HistoryQuery) -> Result<Reply> {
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
    let next = sessions
        .next()
        .and_then(|_| query.offset.checked_add(query.limit));
    Ok(Reply::History(HistoryPage {
        device: query.device,
        entries: vec![],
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

pub(super) fn handle(home: &mut Coordinator, request: &Request) -> Reply {
    dispatch(home, request).unwrap_or_else(|reason| Reply::Refused {
        reason: reason.into(),
    })
}

fn dispatch(home: &mut Coordinator, outer: &Request) -> Result<Reply> {
    let records = home
        .records(Scope::Engine)
        .map_err(|_| "Cannot read workspace")?;
    let mut view = load(&records)?;
    let (key, request) = match outer {
        Request::Keyed { key, request } => (Some(key), request.as_ref()),
        _ => (None, outer),
    };
    match request {
        Request::CloudStatus(workspace) if *workspace == view.workspace => {
            return Ok(Reply::Cloud(Box::new(view)));
        }
        Request::CloudStatus(_) => return Err("Workspace unavailable"),
        Request::PlanCloud(change) => {
            return plan(&view, checked(&view, change)?).map(Reply::CloudPlan);
        }
        Request::DeviceHealth(id) => return device(&view, *id).cloned().map(Reply::Health),
        Request::DeviceHistory(query) => return history(&view, query),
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
    let receipt = format!("{PREFIX}owner/{key}");
    let input = digest(request)?;
    if let Some(record) = records.iter().find(|r| r.key == receipt) {
        let (prior, reply): ([u8; 32], Reply) = serde_json::from_value(record.value.clone())
            .map_err(|_| "Cannot read operation receipt")?;
        if prior != input {
            return Err("Operation id reused with different inputs");
        }
        return Ok(reply);
    }
    let reply = mutate(&mut view, request)?;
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

fn mutate(view: &mut CloudView, request: &Request) -> Result<Reply> {
    match request {
        Request::SignIn(change) => {
            let choice = checked(view, change)?;
            if *choice != SignInChoice::Skip {
                return Err("Connect the selected sign-in provider on a trusted screen");
            }
            view.identity = IdentityView {
                skipped: true,
                ..IdentityView::default()
            };
            Ok(Reply::Identity(view.identity.clone()))
        }
        Request::ApplyCloud(change) => {
            let approved = checked(view, change)?;
            let review = plan(view, &approved.routes)?;
            if approved.id != review.id {
                return Err("Review the changed destination again");
            }
            if review.changed.iter().any(|c| c.status.is_err()) {
                return Err("Connect the provider and grant the listed scopes first");
            }
            if approved.routes.primary != view.routes.primary {
                return Err("Connect both stores before moving the workspace");
            }
            view.routes.clone_from(&approved.routes);
            view.effective = effective(&view.routes);
            Ok(Reply::Cloud(Box::new(view.clone())))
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
            if view.sync.pending == 0 {
                return Err("No pending changes to retry");
            }
            Err("Unlock the vault before retrying sync")
        }
        Request::StartSetup(change) => {
            let setup = checked(view, change)?;
            device(view, setup.device)?;
            if setup.template != Id::default() {
                return Err("Choose an available template");
            }
            let id =
                Id::new(view.revision.saturating_add(1)).map_err(|_| "Session limit reached")?;
            let session = SessionView {
                id,
                request: setup.clone(),
                steps: vec![
                    "Paired locally".into(),
                    "Default template selected".into(),
                    "Verify tools and account access before running work".into(),
                ],
                ready: false,
            };
            view.sessions.push(session.clone());
            Ok(Reply::Setup(session))
        }
        Request::ResumeSetup(change) | Request::RollbackSetup(change) => {
            let id = checked(view, change)?;
            let session = view
                .sessions
                .iter_mut()
                .find(|s| s.id == *id)
                .ok_or("Setup session unavailable")?;
            if matches!(request, Request::RollbackSetup(_)) {
                session.steps = vec!["Setup cancelled before installation".into()];
                session.ready = false;
            }
            Ok(Reply::Setup(session.clone()))
        }
        Request::SetPower(change) => {
            let power = checked(view, change)?;
            device(view, power.device)?;
            if power.start_hour >= 24
                || power.end_hour > 24
                || ((power.sleep || power.wake) && power.start_hour == power.end_hour)
            {
                return Err("Choose a valid local time window");
            }
            let host = view
                .health
                .iter_mut()
                .find(|h| h.device == power.device)
                .ok_or("Device unavailable")?;
            host.policy.clone_from(power);
            Ok(Reply::Health(host.clone()))
        }
        Request::Maintain(change) => {
            device(view, checked(view, change)?.device)?;
            Ok(Reply::Maintenance(Decision {
                applied: false,
                reason: "Deferred until a fresh host activity and safety check".into(),
                reclaimed: 0,
            }))
        }
        Request::ScanMachine(change) => {
            let scan = checked(view, change)?;
            device(view, scan.device)?;
            if scan.mode != ScanMode::Off {
                return Err("Authorize inventory scopes on the target first");
            }
            view.inventory.mode = scan.mode;
            Ok(Reply::Inventory(view.inventory.clone()))
        }
        Request::ConfigureInventory(change) => {
            if *checked(view, change)? != RepoChoice::Local {
                return Err("Verify a private repository on the target first");
            }
            view.inventory.repo = RepoChoice::Local;
            Ok(Reply::Inventory(view.inventory.clone()))
        }
        Request::EditInventory(change) => {
            let edit = checked(view, change)?;
            if edit.device != view.inventory.device
                || edit.correction.is_some()
                || view.inventory.items.remove(&edit.item).is_none()
            {
                return Err("Inspect the current inventory on the target first");
            }
            Ok(Reply::Inventory(view.inventory.clone()))
        }
        Request::ResumeMove(change) | Request::RollbackMove(change) => {
            checked(view, change)?;
            Err("No recoverable move for this workspace")
        }
        Request::CleanupSource(change) => {
            checked(view, change)?;
            Err("No matching retained source")
        }
        Request::UpgradeService(change) => {
            checked(view, change)?;
            Err("Connect a self-hosted service first")
        }
        Request::ApproveDevice(change) => {
            checked(view, change)?;
            Err("Open a current pairing challenge on the trusted device")
        }
        Request::RevokeDevice(change) => {
            checked(view, change)?;
            Err("Use the paired device entry to remove access")
        }
        Request::ResolveSync(change) => {
            checked(view, change)?;
            Err("No matching conflict to resolve")
        }
        Request::PreviewRestore(change) => {
            checked(view, change)?;
            Err("Unlock a verified copy with the appropriate recovery kit")
        }
        Request::ConfirmRestore(change) => {
            checked(view, change)?;
            Err("Preview a verified copy again")
        }
        Request::QueueMobile(change) => {
            checked(view, change)?;
            Err("Queue actions from an authorized phone")
        }
        _ => Err("Unsupported cloud request"),
    }
}
