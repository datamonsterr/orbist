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
    assert_eq!(history.sessions, vec![session]);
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
    let local = network.bind(home.identity().clone(), ([100, 64, 0, 1], 4100).into());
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
    let power = PowerChange {
        device: id,
        wake: true,
        sleep: false,
        start_hour: 9,
        end_hour: 18,
    };
    let request = LocalRequest::SetPower(Change::new(&view, power.clone())).keyed("power".into());
    let LocalReply::Health(target) = call(&mut home, &mut service, request.clone()) else {
        panic!()
    };
    assert_eq!(target.policy, power);
    assert!(
        !service.views().borrow().cloud.as_ref().unwrap().health[0]
            .policy
            .wake
    );
    home.revoke(&worker).unwrap();
    denied(&call(
        &mut home,
        &mut service,
        LocalRequest::DeviceHealth(id),
    ));
    denied(&call(&mut home, &mut service, request));
}
