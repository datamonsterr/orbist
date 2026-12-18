use crate::cloud::Details;
use orbist_engine::personal_cloud::DEFAULT_CATEGORIES;
use orbist_protocol::cloud::{
    Binding, Capability, Category, CloudView, Destination, Effective, HealthView, HistoryPage, Id,
    Issuer, MovePlan, Preview, Profile, ProviderKind, Reason, Resource, SessionView, SetupRequest,
    SignInChoice, SyncConflicts, UnlockMethod, Usage, VERSION,
};
use orbist_protocol::{LocalReply, LocalRequest};

fn id(n: u64) -> Id {
    Id::new(n).unwrap_or_default()
}

pub fn details(reference: bool) -> Details {
    let computers = ["octo-desktop", "studio-mac", "home-server", "laptop"];
    Details {
        workspace: Some("Studio".into()),
        reference,
        destinations: vec![
            (ProviderKind::Cloudflare, "studio.example".into()),
            (ProviderKind::OrbistManaged, "Studio".into()),
        ],
        samples: (1..)
            .zip([12, 12, 11, 10])
            .map(|(n, revision)| {
                (
                    id(n),
                    crate::cloud::Sample {
                        connection: match n {
                            1 => tr!("Local"),
                            2 => tr!("LAN"),
                            3 => "Tailscale",
                            _ => tr!("Offline"),
                        },
                        revision,
                        memory_gb: 16,
                        agents: 1,
                        builds: 0,
                        sign_in: n == 2,
                        phrase: match n {
                            1 => "amber otter",
                            2 => "misty comet",
                            3 => "quiet harbor",
                            _ => "brisk fern",
                        },
                    },
                )
            })
            .collect(),
        devices: computers
            .iter()
            .zip(1..)
            .map(|(name, n)| ((*name).into(), id(n)))
            .collect(),
        lists: vec![
            (Resource::Workspaces, vec!["Studio".into()]),
            (Resource::Computers, computers.map(String::from).to_vec()),
            (Resource::Phones, vec!["iPhone".into(), "Pixel".into()]),
        ],
    }
}

const OBSERVED: u64 = 52_260;

#[derive(Default)]
struct Journal(Vec<orbist_store::Record>);

impl orbist_fleet::Durable for Journal {
    fn records(
        &self,
        scope: orbist_store::Scope,
    ) -> Result<Vec<orbist_store::Record>, orbist_fleet::ReplicaError> {
        Ok(self
            .0
            .iter()
            .filter(|r| r.scope == scope)
            .cloned()
            .collect())
    }

    fn record(
        &mut self,
        changes: &[orbist_store::Change],
    ) -> Result<(), orbist_fleet::ReplicaError> {
        for change in changes {
            match change {
                orbist_store::Change::Put(record) => {
                    self.0
                        .retain(|r| !(r.scope == record.scope && r.key == record.key));
                    self.0.push(record.clone());
                }
                orbist_store::Change::Delete { scope, key } => {
                    self.0.retain(|r| !(r.scope == *scope && r.key == *key));
                }
            }
        }
        Ok(())
    }
}

fn observed(n: u64) -> HealthView {
    let node = orbist_protocol::NodeKey(format!("computer-{n}"));
    let grants = [node.clone()];
    let mut journal = Journal::default();
    let mut view = HealthView {
        device: id(n),
        ..HealthView::default()
    };
    if let Some(device) = orbist_engine::health::Device::authorized(&node, &grants) {
        let offline = n == 4;
        let sample = orbist_engine::health::Sample {
            boot: 1,
            sequence: 1,
            observed: OBSERVED,
            revision: 12,
            session: None,
            pressure: orbist_routing::Pressure {
                free_mib: 8 << 10,
                agent_limit: 3,
                build_limit: 1,
                agents: 0,
                builds: 0,
                battery_percent: offline.then_some(63),
                min_battery: 20,
                celsius: 48,
                max_celsius: 85,
            },
        };
        if device.receive(&mut journal, sample, OBSERVED).is_ok()
            && (!offline || device.disconnect(&mut journal).is_ok())
            && let Ok(history) = device.history(&journal, OBSERVED + 5)
        {
            view = orbist_engine::health::project(id(n), &history);
        }
    }
    view
}

pub fn sample() -> CloudView {
    orbist_trace::skip!("Builds static fixture cloud data for previews and tests");
    let mut view = CloudView {
        version: VERSION,
        sign_in: Some(vec![Issuer::GitHub, Issuer::Google]),
        destinations: vec![Destination {
            kind: ProviderKind::Cloudflare,
            instance: Id::default(),
        }],
        proof: Some(id(9)),
        ..CloudView::default()
    };
    view.sync.categories = vec![
        Category::Preferences,
        Category::Tools,
        Category::Instructions,
        Category::Skills,
        Category::Mcp,
        Category::AccountReferences,
        Category::Projects,
        Category::Policies,
        Category::History,
        Category::Checkpoints,
        Category::Usage,
    ];
    for n in 1..=4 {
        let device = id(n);
        view.health.push(observed(n));
        view.sessions.push(SessionView {
            id: id(n + 10),
            request: SetupRequest {
                device,
                template: Id::default(),
                profile: Profile::Worker,
            },
            steps: vec![
                tr!("Pair").into(),
                tr!("Apply template").into(),
                tr!("Install tools").into(),
            ],
            ready: n != 2,
            state: if n == 2 {
                "Paused".into()
            } else {
                "Ready".into()
            },
            step_details: Vec::new(),
            blocker: None,
            next_action: None,
            can_rollback: false,
        });
    }
    view
}

pub fn seeded() -> Result<orbist_cloud::Ledger, orbist_cloud::Reason> {
    let ledger = orbist_cloud::Ledger::memory()?;
    let workspace = orbist_cloud::Id::default();
    for (resource, count) in [
        (orbist_cloud::Resource::Workspaces, 1),
        (orbist_cloud::Resource::Computers, 4),
        (orbist_cloud::Resource::Phones, 2),
    ] {
        for n in 1..=count {
            if let Ok(device) = orbist_cloud::Id::new(n) {
                ledger.reserve(resource, device, workspace).ok();
            }
        }
    }
    Ok(ledger)
}

pub fn ledger_usage(ledger: &orbist_cloud::Ledger) -> Vec<Usage> {
    orbist_cloud::Resource::SLOTS
        .into_iter()
        .filter_map(|resource| ledger.usage(resource).ok())
        .filter_map(|usage| {
            Some(Usage {
                resource: match usage.resource {
                    orbist_cloud::Resource::Workspaces => Resource::Workspaces,
                    orbist_cloud::Resource::Computers => Resource::Computers,
                    orbist_cloud::Resource::Phones => Resource::Phones,
                    _ => return None,
                },
                used: usage.used,
                limit: usage.limit,
                reset: None,
            })
        })
        .collect()
}

pub fn managed(view: &mut CloudView, usage: &[Usage]) {
    view.identity.issuer = Some(Issuer::GitHub);
    view.routes.primary.kind = ProviderKind::OrbistManaged;
    view.sync.destination = view.routes.primary;
    view.sync.last = Some((1842, 52320));
    view.sync.stalled = Some(Reason::Offline);
    view.sync.pending = 1;
    view.effective = vec![Effective {
        capability: Capability::Sync,
        destination: view.routes.primary,
        inherited: true,
        scopes: vec![Binding::Session],
        limits: usage.to_vec(),
        status: Ok(()),
    }];
}

pub fn request(
    view: &mut CloudView,
    usage: &[Usage],
    request: LocalRequest,
) -> Result<LocalReply, String> {
    orbist_trace::skip!("Simulated cloud replies for desktop fixtures");
    let rev = view.revision;
    let response = match request {
        LocalRequest::SignIn(change) if change.expected == rev => {
            view.identity.skipped = change.value == SignInChoice::Skip;
            view.identity.issuer = match change.value {
                SignInChoice::GitHub => Some(Issuer::GitHub),
                SignInChoice::Google => Some(Issuer::Google),
                SignInChoice::Skip => None,
            };
            LocalReply::Identity(view.identity.clone())
        }
        LocalRequest::PlanCloud(change) if change.expected == rev => {
            return Ok(LocalReply::CloudPlan(MovePlan {
                id: id(5),
                routes: change.value,
                changed: vec![],
                categories: view.sync.categories.clone(),
            }));
        }
        LocalRequest::ApplyCloud(change) if change.expected == rev && change.value.id == id(5) => {
            view.routes = change.value.routes;
            view.sync.destination = view.routes.primary;
            view.sync.last = None;
            view.sync.stalled = None;
            view.sync.pending = 0;
            view.effective.clear();
            if view.routes.primary.kind == ProviderKind::OrbistManaged {
                let issuer = view.identity.issuer;
                managed(view, usage);
                view.identity.issuer = issuer;
            }
            LocalReply::Done
        }
        LocalRequest::SetNetworkMode(_)
        | LocalRequest::SetSync(_)
        | LocalRequest::RetrySync(_)
        | LocalRequest::SyncConflicts(_)
        | LocalRequest::ResolveConflicts(_)
        | LocalRequest::RequestKitExport(_)
        | LocalRequest::ExportAccountKit(_)
        | LocalRequest::RetireAccountKit(_)
        | LocalRequest::UnlockWorkspace(_) => {
            return sync_and_kit_request(view, request);
        }
        LocalRequest::PreviewRestore(change)
            if change.expected == rev && change.value.proof == id(9) =>
        {
            let (revision, confirmed_at) = view.sync.last.ok_or_else(String::new)?;
            if change.value.copy != id(revision) {
                return Err(String::new());
            }
            return Ok(LocalReply::RecoveryPreview(Preview {
                id: id(7),
                workspace: view.workspace,
                revision,
                confirmed_at,
                destination: id(1),
                local_bytes_at_risk: 512,
            }));
        }
        LocalRequest::ConfirmRestore(change) if change.expected == rev && change.value == id(7) => {
            LocalReply::Restored(rev + 1)
        }
        LocalRequest::DeviceHistory(query) => {
            let sessions = view
                .sessions
                .iter()
                .filter(|s| s.request.device == query.device)
                .cloned()
                .collect();
            return Ok(LocalReply::History(HistoryPage {
                device: query.device,
                entries: vec![tr!("14:29 · Build finished · Moonrise / Star chart").into()],
                sessions,
                next: None,
            }));
        }
        LocalRequest::ResumeSetup(change) if change.expected == rev => {
            return Ok(LocalReply::Pending(change.value));
        }
        _ => return Err(String::new()),
    };
    view.revision += 1;
    Ok(response)
}

fn sync_and_kit_request(view: &mut CloudView, request: LocalRequest) -> Result<LocalReply, String> {
    orbist_trace::skip!("Simulated sync policy and recovery kit replies for desktop fixtures");
    let rev = view.revision;
    let response = match request {
        LocalRequest::SetNetworkMode(change) if change.expected == rev => {
            view.network = change.value;
            LocalReply::Cloud(Box::new(view.clone()))
        }
        LocalRequest::SetSync(change) if change.expected == rev => {
            if change.value.retention == 0 {
                return Err(String::new());
            }
            let edits = change.value.edits.map(|_| Category::RawEdits);
            view.sync.categories = DEFAULT_CATEGORIES
                .into_iter()
                .chain(edits)
                .filter(|c| !change.value.excluded.contains(c))
                .collect();
            view.sync.policy = change.value;
            LocalReply::Sync(view.sync.clone())
        }
        LocalRequest::RetrySync(change) if change.expected == rev => {
            view.sync.stalled = None;
            LocalReply::Sync(view.sync.clone())
        }
        LocalRequest::SyncConflicts(workspace) if workspace == view.workspace => {
            return Ok(LocalReply::SyncConflicts(SyncConflicts {
                version: view.version,
                workspace: view.workspace,
                revision: view.revision,
                remote: None,
                conflicts: Vec::new(),
            }));
        }
        LocalRequest::ResolveConflicts(change) if change.expected == rev => {
            view.sync.stalled = None;
            LocalReply::Sync(view.sync.clone())
        }
        LocalRequest::RequestKitExport(workspace) if workspace == view.workspace => {
            return Ok(LocalReply::KitRequest(id(11)));
        }
        LocalRequest::ExportAccountKit(change)
            if change.expected == rev && change.value.kept_offline =>
        {
            return Ok(LocalReply::AccountKit("fixture-kit".into()));
        }
        LocalRequest::RetireAccountKit(change) if change.expected == rev && change.value => {
            view.kit_available = false;
            LocalReply::Done
        }
        LocalRequest::UnlockWorkspace(change) if change.expected == rev => {
            match change.value.method {
                UnlockMethod::AccountKit(_) | UnlockMethod::WorkspaceKit(_) => {
                    let target = change.value.workspace;
                    view.identity.locked.retain(|id| *id != target);
                    if !view.unlocked_workspaces.contains(&target) {
                        view.unlocked_workspaces.push(target);
                    }
                    LocalReply::Identity(view.identity.clone())
                }
                UnlockMethod::DeviceApproval(_) => return Err(String::new()),
            }
        }
        _ => return Err(String::new()),
    };
    view.revision += 1;
    Ok(response)
}
