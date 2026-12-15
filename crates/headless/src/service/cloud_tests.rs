use super::tests::{call, open};
use super::{LocalReply, LocalRequest};
use orbist_protocol::cloud::*;

fn denied(reply: LocalReply) {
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
    denied(call(&mut home, &mut service, skip.clone()));
    denied(call(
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
    denied(call(&mut home, &mut service, skip.keyed("stale".into())));
    let altered = LocalRequest::SignIn(Change::new(&original, SignInChoice::Google))
        .keyed("pc4-launch-1".into());
    denied(call(&mut home, &mut service, altered));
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
        denied(call(&mut home, &mut service, approve));
    }
    denied(call(
        &mut home,
        &mut service,
        LocalRequest::CloudStatus(Id::new(2).unwrap()),
    ));
    let mut invalid = Change::new(&view, PolicyChange::default());
    invalid.version += 1;
    denied(call(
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
    denied(call(
        &mut home,
        &mut service,
        LocalRequest::DeviceHealth(Id::new(2).unwrap()),
    ));
}
