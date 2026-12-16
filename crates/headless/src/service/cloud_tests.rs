use super::tests::{call, open};
use super::{LocalReply, LocalRequest};
use orbist_protocol::cloud::*;

fn denied(reply: &LocalReply) {
    assert!(matches!(reply, LocalReply::Refused { .. }), "{reply:?}");
}

#[test]
fn skip_watch_and_replay_after_restart() {
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open(folder.path());
    let views = service.views();
    let original = views.borrow().cloud.clone().unwrap();
    assert_eq!(original.routes.primary, Destination::default());
    assert!(!original.identity.skipped);
    assert_eq!(original.effective.len(), 9);
    let skip = LocalRequest::SignIn(Change::new(&original, SignInChoice::Skip));
    denied(&call(&mut home, &mut service, skip.clone()));
    denied(&call(
        &mut home,
        &mut service,
        skip.clone().keyed(String::new()),
    ));
    let request = skip.clone().keyed("pc4-launch-1".into());
    let response = call(&mut home, &mut service, request.clone());
    assert!(matches!(
        response,
        LocalReply::Identity(IdentityView { skipped: true, .. })
    ));
    assert!(views.borrow().cloud.as_ref().unwrap().identity.skipped);
    drop((home, service));
    let (mut home, mut service) = open(folder.path());
    assert_eq!(call(&mut home, &mut service, request), response);
    denied(&call(&mut home, &mut service, skip.keyed("stale".into())));
    let altered = LocalRequest::SignIn(Change::new(&original, SignInChoice::Google))
        .keyed("pc4-launch-1".into());
    denied(&call(&mut home, &mut service, altered));
    let view = service.views().borrow().cloud.clone().unwrap();
    assert!(view.identity.skipped);
    assert_eq!(view.revision, 1);
    assert_eq!(
        call(
            &mut home,
            &mut service,
            LocalRequest::CloudStatus(Id::default())
        ),
        LocalReply::Cloud(view)
    );
}

#[test]
fn review_switch_cancel_and_scope() {
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open(folder.path());
    let view = service.views().borrow().cloud.clone().unwrap();
    for kind in ProviderKind::SELF_HOSTED {
        let routes = RouteChange {
            primary: Destination {
                kind,
                ..Destination::default()
            },
            ..RouteChange::default()
        };
        let LocalReply::CloudPlan(plan) = call(
            &mut home,
            &mut service,
            LocalRequest::PlanCloud(Change::new(&view, routes.clone())),
        ) else {
            panic!()
        };
        assert_eq!(plan.routes, routes);
        assert_eq!(plan.categories.len(), 11);
        assert!(
            plan.changed
                .iter()
                .all(|c| c.destination.kind == kind && c.status.is_err() && !c.scopes.is_empty())
        );
        let approve = LocalRequest::ApplyCloud(Change::new(
            &view,
            ApprovedPlan {
                id: plan.id,
                routes,
            },
        ))
        .keyed("apply".into());
        denied(&call(&mut home, &mut service, approve));
    }
    denied(&call(
        &mut home,
        &mut service,
        LocalRequest::CloudStatus(Id::new(2).unwrap()),
    ));
    let mut invalid = Change::new(&view, PolicyChange::default());
    invalid.version += 1;
    denied(&call(
        &mut home,
        &mut service,
        LocalRequest::SetSync(invalid).keyed("future".into()),
    ));
    assert_eq!(service.views().borrow().cloud.as_ref(), Some(&view));
}

#[test]
fn selective_sync_and_device_history() {
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open(folder.path());
    let view = service.views().borrow().cloud.clone().unwrap();
    let policy = PolicyChange {
        excluded: [Category::History].into(),
        ..PolicyChange::default()
    };
    let request = LocalRequest::SetSync(Change::new(&view, policy)).keyed("exclude".into());
    let LocalReply::Sync(sync) = call(&mut home, &mut service, request) else {
        panic!()
    };
    assert!(!sync.categories.contains(&Category::History));
    assert!(!sync.categories.contains(&Category::RawEdits));
    let device = Id::default();
    let view = service.views().borrow().cloud.clone().unwrap();
    let setup = LocalRequest::StartSetup(Change::new(
        &view,
        SetupRequest {
            device,
            template: Id::default(),
            profile: Profile::Worker,
        },
    ))
    .keyed("setup".into());
    let LocalReply::Setup(session) = call(&mut home, &mut service, setup) else {
        panic!()
    };
    let LocalReply::History(history) = call(
        &mut home,
        &mut service,
        LocalRequest::DeviceHistory(HistoryQuery {
            device,
            offset: 0,
            limit: 10,
        }),
    ) else {
        panic!()
    };
    assert!(!session.ready);
    let id = session.id;
    assert_eq!(history.sessions, vec![session]);
    let mut grants = orbist_engine::setup::SetupGrants::local_only();
    grants.grant_consent("target-login", orbist_engine::setup::ConsentKind::NewTrust);
    service.cloud.setup_grants.insert(id, grants);
    let view = service.views().borrow().cloud.clone().unwrap();
    let resume = LocalRequest::ResumeSetup(Change::new(&view, id)).keyed("resume".into());
    assert!(matches!(
        call(&mut home, &mut service, resume),
        LocalReply::Setup(SessionView { ready: true, .. })
    ));
    denied(&call(
        &mut home,
        &mut service,
        LocalRequest::DeviceHealth(Id::new(2).unwrap()),
    ));
}

struct Login;
impl orbist_cloud::OidcClient for Login {
    fn authenticate(
        &self,
        issuer: Issuer,
        nonce: &[u8; 32],
    ) -> Result<orbist_cloud::Claims, Reason> {
        Ok(orbist_cloud::Claims {
            issuer,
            nonce: *nonce,
            subject: "opaque".into(),
            audience: "orbist".into(),
            email: String::new(),
            expires: u64::MAX,
        })
    }
    fn discover(&self, _: &orbist_cloud::Subject) -> Result<Vec<Id>, Reason> {
        Ok(vec![Id::new(2)?])
    }
}
struct Platform;
impl orbist_cloud::Platform for Platform {
    fn ensure(&mut self, _: Destination, _: Binding) -> Result<Id, Reason> {
        Ok(Id::default())
    }
}

#[test]
fn bound_identity_encrypted_retry_and_verified_move() {
    use orbist_cloud::{Custody, Plan, PrivateKey, Provider, Service, Store};
    use orbist_engine::{execution::Scrubber, personal_cloud::Sync};
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open(folder.path());
    let id = Id::default();
    let local = Destination::default();
    let docker = Destination {
        kind: ProviderKind::Docker,
        instance: id,
    };
    let source = Store::create(&folder.path().join("local"), local, id).unwrap();
    let target = Store::stage(&folder.path().join("docker"), docker, id).unwrap();
    let mut provider = Service::new(docker);
    provider.provision(&Plan::free(), &mut Platform).unwrap();
    let keys = Custody::new(id, PrivateKey::generate().public());
    let mut sync = Sync::new(local, id);
    sync.stage(
        &keys,
        id,
        &[(
            Category::Preferences,
            serde_json::json!({"name":"appearance"}),
        )],
        &Scrubber::new([]).unwrap(),
    )
    .unwrap();
    service.cloud.providers = vec![(Service::default(), source), (provider, target)];
    service.cloud.login = Some(Box::new(Login));
    service.cloud.sync = Some((sync, keys, folder.path().join("pending")));
    let current = |service: &super::Service| service.views().borrow().cloud.clone().unwrap();
    let sign = LocalRequest::SignIn(Change::new(&current(&service), SignInChoice::Google))
        .keyed("google".into());
    let LocalReply::Identity(ident) = call(&mut home, &mut service, sign) else {
        panic!()
    };
    assert_eq!(ident.locked, vec![Id::new(2).unwrap()]);
    assert_eq!(current(&service).destinations, [local, docker]);
    denied(&call(
        &mut home,
        &mut service,
        LocalRequest::CloudStatus(ident.locked[0]),
    ));
    let retry =
        LocalRequest::RetrySync(Change::new(&current(&service), local)).keyed("sync".into());
    let response = call(&mut home, &mut service, retry.clone());
    assert!(matches!(
        response,
        LocalReply::Sync(SyncState {
            last: Some((1, _)),
            pending: 0,
            ..
        })
    ));
    assert_eq!(call(&mut home, &mut service, retry), response);
    let routes = RouteChange {
        primary: docker,
        ..RouteChange::default()
    };
    let plan = LocalRequest::PlanCloud(Change::new(&current(&service), routes.clone()));
    let LocalReply::CloudPlan(plan) = call(&mut home, &mut service, plan) else {
        panic!()
    };
    let apply = LocalRequest::ApplyCloud(Change::new(
        &current(&service),
        ApprovedPlan {
            id: plan.id,
            routes,
        },
    ))
    .keyed("move".into());
    assert_eq!(
        call(&mut home, &mut service, apply),
        LocalReply::Pending(plan.id)
    );
    for _ in 0..5 {
        service.advance(&mut home);
    }
    assert_eq!(current(&service).routes.primary, docker);
    assert_eq!(
        service.cloud.providers[0].1.head().unwrap(),
        service.cloud.providers[1].1.head().unwrap()
    );
    assert!(
        service.cloud.providers[0]
            .1
            .write(1, Id::new(3).unwrap(), b"late")
            .is_err()
    );
    let clean = LocalRequest::CleanupSource(Change::new(
        &current(&service),
        ApprovedPrune {
            id: plan.id,
            source: local,
        },
    ))
    .keyed("cleanup".into());
    assert_eq!(call(&mut home, &mut service, clean), LocalReply::Done);
}

#[tokio::test]
async fn health_is_scoped_to_live_membership() {
    use orbist_fleet::{Device, exchange};
    use orbist_net::MemoryNetwork;
    use orbist_protocol::{DeviceKey, NodeKey, PeerIdentity, Role, Timestamp};
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open(folder.path());
    let network = MemoryNetwork::new();
    let worker = NodeKey("worker-key".into());
    let peer = PeerIdentity {
        node_key: worker.clone(),
        device_name: "worker".into(),
        tailnet_id: home.identity().tailnet_id.clone(),
    };
    let local = network.bind(home.identity().clone(), ([127, 0, 0, 1], 0).into());
    let remote = network.bind(peer, ([100, 64, 0, 2], 4100).into());
    let mut device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    device.accept_offer(
        home.issue_offer("worker", Role::Worker, Timestamp(1_000_000))
            .unwrap(),
    );
    exchange(&mut home, &local, &mut device, &remote, Timestamp(10))
        .await
        .unwrap();
    service.advance(&mut home);
    let view = service.views().borrow().cloud.clone().unwrap();
    let id = *view
        .device_names
        .iter()
        .find(|(_, name)| **name == worker.0)
        .unwrap()
        .0;
    let request = LocalRequest::Maintain(Change::new(
        &view,
        MaintenanceRequest {
            device: id,
            action: Action::LimitConcurrency(1),
        },
    ))
    .keyed("limit".into());
    let reply = call(&mut home, &mut service, request.clone());
    assert!(matches!(reply, LocalReply::Maintenance(_)));
    assert_eq!(call(&mut home, &mut service, request.clone()), reply);
    home.revoke(&worker).unwrap();
    denied(&call(
        &mut home,
        &mut service,
        LocalRequest::DeviceHealth(id),
    ));
    denied(&call(&mut home, &mut service, request));
}

#[test]
fn scoped_inventory_forget_and_stop() {
    use orbist_engine::inventory::{
        self as inv, ConsentId, DeviceId, MachineScanner, Platform, RawResources, ScanConsent,
        SimulatedAdapter, VaultCatalog,
    };
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open(folder.path());
    let id = Id::default();
    let local = DeviceId::new("local").unwrap();
    let mut scanner = MachineScanner::new(local.clone(), VaultCatalog::default());
    scanner.set_consent(ScanConsent::new(
        ConsentId::new("resources").unwrap(),
        local,
        inv::ScanMode::Continuous,
        [inv::Scope::Resources].into(),
    ));
    let mut adapter = SimulatedAdapter::new(
        Platform::Linux,
        std::collections::BTreeMap::new(),
        std::collections::BTreeMap::new(),
        vec![],
        RawResources {
            os: "linux".into(),
            arch: "x86_64".into(),
            cpu_cores: 8,
            memory_mb: 16384,
            disk_free_mb: 120_000,
        },
    );
    let current = |service: &super::Service| service.views().borrow().cloud.clone().unwrap();
    let scan = |mode| ScanRequest { device: id, mode };
    let start =
        LocalRequest::ScanMachine(Change::new(&current(&service), scan(ScanMode::Continuous)))
            .keyed("scan".into());
    denied(&call(&mut home, &mut service, start.clone()));
    adapter.queue_change(inv::RawChange::ResourcesUpdated(RawResources {
        os: "linux".into(),
        arch: "x86_64".into(),
        cpu_cores: 8,
        memory_mb: 8192,
        disk_free_mb: 120_000,
    }));
    service.cloud.inventory = Some((scanner, Box::new(adapter)));
    let LocalReply::Inventory(inventory) = call(&mut home, &mut service, start) else {
        panic!()
    };
    service.advance(&mut home);
    assert_ne!(inventory.items, current(&service).inventory.items);
    let item = *inventory.items.keys().next().unwrap();
    let edit = LocalRequest::EditInventory(Change::new(
        &current(&service),
        InventoryEdit {
            device: id,
            item,
            correction: None,
        },
    ))
    .keyed("forget".into());
    let LocalReply::Inventory(inventory) = call(&mut home, &mut service, edit) else {
        panic!()
    };
    assert!(!inventory.items.contains_key(&item));
    let stop = LocalRequest::ScanMachine(Change::new(&current(&service), scan(ScanMode::Off)))
        .keyed("withdraw".into());
    assert!(matches!(
        call(&mut home, &mut service, stop),
        LocalReply::Inventory(_)
    ));
    assert!(!service.cloud.inventory.as_ref().unwrap().0.is_watching());
    let denied_scan =
        LocalRequest::ScanMachine(Change::new(&current(&service), scan(ScanMode::Once)))
            .keyed("again".into());
    denied(&call(&mut home, &mut service, denied_scan));
}

#[test]
fn mobile_approval_and_replay_recheck_grants() {
    use orbist_mobile::outbox::{Action as MobileAction, Authority, Grants, Outbox};
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open(folder.path());
    let mut authority = Authority::new("workspace", 1).unwrap();
    authority
        .enroll(
            "local",
            Grants {
                approve_role: Some("worker".into()),
                ..Grants::default()
            },
        )
        .unwrap();
    authority.enroll("phone", Grants::default()).unwrap();
    let challenge = authority
        .challenge("peer-key", "worker", "peer", u64::MAX)
        .unwrap();
    let mut phone = Outbox::open(folder.path(), "workspace", "phone", &[7; 32]).unwrap();
    phone
        .queue("ask", MobileAction::Ask("check".into()))
        .unwrap();
    let id = Id::default();
    service.cloud.mobile = Some((authority, 1));
    service.cloud.challenges.insert(id, (id, challenge));
    service.cloud.phones.insert(id, phone);
    let current = |service: &super::Service| service.views().borrow().cloud.clone().unwrap();
    let approval = DeviceApproval {
        device: id,
        challenge: id,
    };
    let approve = LocalRequest::ApproveDevice(Change::new(&current(&service), approval.clone()))
        .keyed("grant".into());
    assert_eq!(call(&mut home, &mut service, approve), LocalReply::Done);
    let replay = LocalRequest::ApproveDevice(Change::new(&current(&service), approval))
        .keyed("replay".into());
    denied(&call(&mut home, &mut service, replay));
    let deliver =
        LocalRequest::QueueMobile(Change::new(&current(&service), id)).keyed("reconnect".into());
    assert_eq!(call(&mut home, &mut service, deliver), LocalReply::Done);
    assert_eq!(
        service.cloud.mobile.as_ref().unwrap().0.applied().count(),
        1
    );
}

#[test]
fn resolve_only_reviewed_sync_policy() {
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open(folder.path());
    let id = Id::default();
    let view = service.views().borrow().cloud.clone().unwrap();
    let policy = PolicyChange {
        retention: 4,
        ..PolicyChange::default()
    };
    let request = LocalRequest::ResolveSync(Change::new(
        &view,
        Resolution {
            conflict: id,
            choice: id,
        },
    ))
    .keyed("resolve".into());
    denied(&call(&mut home, &mut service, request.clone()));
    service
        .cloud
        .conflicts
        .insert(id, (view.revision, [(id, policy.clone())].into()));
    let LocalReply::Sync(sync) = call(&mut home, &mut service, request) else {
        panic!()
    };
    assert_eq!(sync.policy, policy);
}

struct Sensors;

impl orbist_engine::inventory::host::HostSource for Sensors {
    fn file(&self, path: &str) -> Option<String> {
        match path {
            "/proc/meminfo" => Some("MemTotal: 16000000 kB\nMemAvailable: 8192000 kB\n".into()),
            "/sys/class/power_supply/BAT0/capacity" => Some("80\n".into()),
            "/sys/class/thermal/thermal_zone0/temp" => Some("41000\n".into()),
            _ => None,
        }
    }

    fn command(&self, program: &str, _: &[&str]) -> Result<String, String> {
        match program {
            "date" => Ok("10\n".into()),
            "vm_stat" => Ok(
                "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 100000.\nPages inactive: 100000.\n"
                    .into(),
            ),
            "pmset" => Ok("InternalBattery-0 80%; charging\n".into()),
            "powershell" => Ok("8388608\r\n80\r\n".into()),
            other => Err(format!("{other} unavailable")),
        }
    }
}

fn sensed(folder: &std::path::Path) -> (orbist_fleet::Coordinator, crate::service::Service) {
    let runtime = crate::service::cloud::Runtime {
        host: Some(std::sync::Arc::new(Sensors)),
        ..crate::service::cloud::Runtime::default()
    };
    crate::service::tests::open_with(folder, runtime)
}

#[test]
fn reading_health_does_not_propose_writes_while_the_other_replica_is_offline() {
    use orbist_fleet::{Coordinator, Link, Replica, Replicated, Topology};
    use orbist_store::{Scope, Store};

    let folder = tempfile::tempdir().unwrap();
    let (desk, service) = sensed(folder.path());
    let topology = Topology {
        data_voters: vec!["desk".into(), "spare".into()],
        witness: Some("judge".into()),
    };
    let store = Store::open(&folder.path().join("replica.redb")).unwrap();
    let replica = Link::new(Replica::open("desk", store, topology).unwrap());
    let durable = Replicated::new(replica.clone(), Vec::<Link>::new());
    let address = ([127, 0, 0, 1], 0).into();
    let mut home = Coordinator::restore(desk.identity().clone(), address, durable).unwrap();
    let before = replica.lock().records(Scope::Log).unwrap();
    let view = service.cloud.read(&mut home).unwrap();
    assert_eq!(view.health[0].last_contact, None);
    assert_eq!(replica.lock().records(Scope::Log).unwrap(), before);
}

#[test]
fn health_is_sampled_from_the_host_and_reclaim_removes_only_owned_caches() {
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = sensed(folder.path());
    let LocalReply::Health(health) = call(
        &mut home,
        &mut service,
        LocalRequest::DeviceHealth(Id::default()),
    ) else {
        panic!()
    };
    assert!(health.last_contact.is_some());
    assert!(health.free_memory.is_some_and(|mib| mib > 0));
    assert_eq!(health.recommendation, "No adjustment recommended");
    assert!(!health.stale);

    let cache = folder.path().join("cache");
    for (name, owned) in [("7", true), ("8", false)] {
        let dir = cache.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("blob"), vec![1u8; 2048]).unwrap();
        std::fs::write(dir.join(".rebuildable"), b"").unwrap();
        if owned {
            std::fs::write(dir.join(".orbist-cache"), b"").unwrap();
        }
    }
    let reclaim = |service: &mut crate::service::Service, home: &mut _, slot: u64, key: &str| {
        let view = service.views().borrow().cloud.clone().unwrap();
        let request = MaintenanceRequest {
            device: Id::default(),
            action: Action::Reclaim(Id::new(slot).unwrap()),
        };
        let LocalReply::Maintenance(decision) = call(
            home,
            service,
            LocalRequest::Maintain(Change::new(&view, request)).keyed(key.into()),
        ) else {
            panic!()
        };
        decision
    };
    let owned = reclaim(&mut service, &mut home, 7, "reclaim-owned");
    assert!(owned.applied, "{owned:?}");
    assert!(owned.reclaimed >= 2048);
    assert!(!cache.join("7").exists());
    let foreign = reclaim(&mut service, &mut home, 8, "reclaim-foreign");
    assert!(!foreign.applied);
    assert_eq!(foreign.reclaimed, 0);
    assert!(cache.join("8/blob").exists());
}

#[test]
fn retired_power_controls_are_rejected_across_restart() {
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = sensed(folder.path());
    let view = service.views().borrow().cloud.clone().unwrap();
    let device = Id::default();
    let policy = PowerChange {
        device,
        wake: true,
        sleep: true,
        start_hour: 9,
        end_hour: 18,
    };
    let enable = LocalRequest::SetPower(Change::new(&view, policy.clone()));
    denied(&call(
        &mut home,
        &mut service,
        enable.clone().keyed("new".into()),
    ));
    let mut controls = vec![(
        enable,
        LocalReply::Health(HealthView {
            policy,
            ..HealthView::default()
        }),
    )];
    for action in [Action::Sleep, Action::Wake] {
        controls.push((
            LocalRequest::Maintain(Change::new(&view, MaintenanceRequest { device, action })),
            LocalReply::Maintenance(Decision {
                applied: true,
                reason: "Applied".into(),
                reclaimed: 0,
            }),
        ));
    }
    for (id, (request, reply)) in controls.iter().enumerate() {
        use sha2::{Digest, Sha256};
        let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(request).unwrap()).into();
        home.commit_with(
            None,
            &[orbist_store::Change::Put(orbist_store::Record {
                scope: orbist_store::Scope::Engine,
                key: format!("personal-cloud/owner/{id}"),
                updated_at: view.revision,
                value: serde_json::json!([digest, reply]),
            })],
        )
        .unwrap();
    }
    drop((home, service));
    let (mut home, mut service) = sensed(folder.path());
    for (id, (request, _)) in controls.into_iter().enumerate() {
        denied(&call(
            &mut home,
            &mut service,
            request.keyed(id.to_string()),
        ));
    }
    let LocalReply::Health(health) =
        call(&mut home, &mut service, LocalRequest::DeviceHealth(device))
    else {
        panic!()
    };
    assert_eq!(health.policy, PowerChange::default());
    assert_eq!(
        service.views().borrow().cloud.as_ref().unwrap().revision,
        view.revision
    );
}

fn latest(home: &mut orbist_fleet::Coordinator) -> orbist_engine::health::History {
    use orbist_engine::{desktop::Journal, health::Device};
    let node = home.identity().node_key.clone();
    Device::authorized(&node, std::slice::from_ref(&node))
        .unwrap()
        .history(&Journal(home), crate::view::millis() / 1000)
        .unwrap()
}

fn pressure_of(home: &mut orbist_fleet::Coordinator) -> (u32, u32) {
    let history = latest(home);
    let p = history.samples.last().unwrap().sample.pressure;
    (p.agents, p.builds)
}

fn reserve(
    home: &mut orbist_fleet::Coordinator,
    task: &str,
    machine: &str,
    kind: orbist_engine::execution::WorkKind,
) {
    use orbist_engine::{
        desktop::Journal,
        execution::{self, Resources, Routed, Urgency},
    };
    use orbist_fleet::Durable;
    let held = Routed {
        machine: machine.to_owned(),
        borrowed: Vec::new(),
        account: None,
        model: None,
        reuse_session: false,
        kind,
        resources: Resources::default(),
        urgency: Urgency::Normal,
        background: false,
        released: false,
    };
    Journal(home)
        .record(&execution::claim(task, &held).unwrap())
        .unwrap();
}

#[test]
fn a_running_agent_turns_the_local_recommendation_busy() {
    use orbist_engine::health::Reason;
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = sensed(folder.path());
    assert_eq!(pressure_of(&mut home), (0, 0));
    assert_eq!(latest(&mut home).recommendation(), None);
    service.cloud.sample_health(&mut home, 1);
    assert_eq!(pressure_of(&mut home), (1, 0));
    assert_eq!(latest(&mut home).recommendation(), Some(Reason::Busy));
    let LocalReply::Health(health) = call(
        &mut home,
        &mut service,
        LocalRequest::DeviceHealth(Id::default()),
    ) else {
        panic!()
    };
    assert_ne!(health.recommendation, "No adjustment recommended");
    service.cloud.sample_health(&mut home, 0);
    assert_eq!(latest(&mut home).recommendation(), None);
}

#[test]
fn builds_are_counted_apart_from_agents() {
    use orbist_engine::execution::WorkKind;
    let folder = tempfile::tempdir().unwrap();
    let (mut home, service) = sensed(folder.path());
    reserve(&mut home, "build-1", "desk", WorkKind::Build);
    reserve(&mut home, "build-2", "desk", WorkKind::Build);
    reserve(&mut home, "elsewhere", "other", WorkKind::Build);
    service.cloud.sample_health(&mut home, 0);
    assert_eq!(pressure_of(&mut home), (0, 2));
    service.cloud.sample_health(&mut home, 3);
    assert_eq!(pressure_of(&mut home), (3, 2));
}

#[test]
fn a_run_that_is_both_reserved_and_live_is_counted_once() {
    use orbist_engine::execution::{self, WorkKind};
    let folder = tempfile::tempdir().unwrap();
    let (mut home, service) = sensed(folder.path());
    // Routing holds the turn the service is also running; routing takes the `max`.
    reserve(&mut home, "turn", "desk", WorkKind::Agent);
    service.cloud.sample_health(&mut home, 1);
    assert_eq!(pressure_of(&mut home), (1, 0));
    // A held agent that is no longer running is routing's load, not a live one.
    service.cloud.sample_health(&mut home, 0);
    assert_eq!(pressure_of(&mut home), (0, 0));
    execution::release(&mut orbist_engine::desktop::Journal(&mut home), "turn").unwrap();
    service.cloud.sample_health(&mut home, 1);
    assert_eq!(pressure_of(&mut home), (1, 0));
}

#[test]
fn short_turns_and_a_build_on_the_same_task_release_independently() {
    use super::{Report, SAMPLE_EVERY};
    use orbist_engine::{
        desktop::Journal,
        execution::{self, WorkKind},
    };
    use std::sync::Arc;

    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = sensed(folder.path());
    reserve(&mut home, "shared", "desk", WorkKind::Build);
    for task in ["shared", "two", "three"] {
        service.stops.insert(task.into(), Arc::default());
    }
    let stops = service.stops.clone();
    service.sampled -= SAMPLE_EVERY;
    service.advance(&mut home);
    assert_eq!(pressure_of(&mut home), (3, 1));

    for (task, left) in [("two", 2), ("two", 2), ("three", 1), ("shared", 0)] {
        service.take(
            &mut home,
            Report::Done(
                task.into(),
                Arc::clone(&stops[task]),
                Err("stopped".into()),
                None,
            ),
        );
        service.sampled -= SAMPLE_EVERY;
        service.advance(&mut home);
        assert_eq!(pressure_of(&mut home), (left, 1));
    }
    for _ in 0..2 {
        execution::release(&mut Journal(&mut home), "shared").unwrap();
    }
    service.sampled -= SAMPLE_EVERY;
    service.advance(&mut home);
    assert_eq!(pressure_of(&mut home), (0, 0));
}

#[test]
fn rapid_restart_replaces_pre_crash_pressure_even_in_the_same_boot_second() {
    use orbist_engine::{desktop::Journal, health::Device};

    let folder = tempfile::tempdir().unwrap();
    let (mut home, service) = sensed(folder.path());
    let node = home.identity().node_key.clone();
    let device = Device::authorized(&node, std::slice::from_ref(&node)).unwrap();
    let reading = *latest(&mut home).samples.last().unwrap();
    let mut sample = reading.sample;
    sample.sequence += 10_000;
    sample.pressure.agents = 9;
    sample.pressure.builds = 3;
    assert!(
        device
            .receive(&mut Journal(&mut home), sample, reading.received)
            .unwrap()
    );
    assert_eq!(pressure_of(&mut home), (9, 3));
    drop((home, service));

    let (mut home, _service) = sensed(folder.path());
    assert_eq!(pressure_of(&mut home), (0, 0));
}

#[test]
fn late_cutoff_does_not_remove_a_newer_turn_from_live_pressure() {
    use super::{Report, SAMPLE_EVERY};
    use orbist_engine::execution::{Cause, CutOff, DriveError};
    use std::sync::Arc;

    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = sensed(folder.path());
    service.stops.insert("same".into(), Arc::default());
    let late = Report::Done(
        "same".into(),
        Arc::clone(&service.stops["same"]),
        Err(DriveError::CutOff(CutOff {
            cause: Cause::RateLimit,
            pool: "claude".into(),
            resets_at: None,
        })),
        None,
    );
    let replacement = Arc::default();
    service
        .stops
        .insert("same".into(), Arc::clone(&replacement));
    service.take(&mut home, late);
    service.sampled -= SAMPLE_EVERY;
    service.advance(&mut home);
    assert_eq!(pressure_of(&mut home), (1, 0));
    assert!(Arc::ptr_eq(&service.stops["same"], &replacement));
}
