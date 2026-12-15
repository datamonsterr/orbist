use crate::cloud::Details;
use orbist_protocol::cloud::{
    Binding, Capability, Category, CloudView, Destination, Effective, HealthView, HistoryPage, Id,
    Issuer, MovePlan, PowerChange, Preview, Profile, ProviderKind, Reason, Resource, SessionView,
    SetupRequest, SignInChoice, Usage, VERSION,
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

pub fn sample() -> CloudView {
    let mut view = CloudView {
        version: VERSION,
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
        let stale = n == 4;
        view.health.push(HealthView {
            device,
            stale,
            last_contact: Some(52260),
            power: if stale {
                tr!("Battery")
            } else {
                tr!("Plugged in")
            }
            .into(),
            free_memory: Some(8 << 10),
            agent_slots: 3,
            build_slots: 1,
            recommendation: if stale {
                tr!("Reconnect before dispatch")
            } else {
                tr!("Balanced")
            }
            .into(),
            policy: PowerChange {
                device,
                ..PowerChange::default()
            },
        });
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
        });
    }
    view
}

pub fn managed(view: &mut CloudView) {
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
        limits: Resource::SLOTS
            .into_iter()
            .zip([1, 4, 2])
            .map(|(resource, used)| Usage {
                resource,
                used,
                limit: resource.limit(),
                reset: None,
            })
            .collect(),
        status: Ok(()),
    }];
}

pub fn request(view: &mut CloudView, request: LocalRequest) -> Result<LocalReply, String> {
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
                managed(view);
                view.identity.issuer = issuer;
            }
            LocalReply::Done
        }
        LocalRequest::SetPower(change) if change.expected == rev => {
            let host = view
                .health
                .iter_mut()
                .find(|h| h.device == change.value.device)
                .ok_or_else(String::new)?;
            host.policy = change.value;
            LocalReply::Health(host.clone())
        }
        LocalRequest::RetrySync(change) if change.expected == rev => {
            view.sync.stalled = None;
            LocalReply::Sync(view.sync.clone())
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
