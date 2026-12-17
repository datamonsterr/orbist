use super::{mobile::WRITER, *};
use crate::service::tests::{call, open_with};
use orbist_cloud::{PrivateKey, Reason as Why};
use orbist_engine::personal_cloud::{Confirmed, Recovery};
use orbist_protocol::LocalRequest;
use orbist_protocol::cloud::{Change, DeviceApproval, Resource, SignInChoice};
use serde_json::{Value, json};
use std::fs;

fn current(service: &crate::service::Service) -> CloudView {
    *service.views().borrow().cloud.clone().unwrap()
}

fn starved() -> Vec<cloud::Usage> {
    let mut limits = cloud::Service::new(Destination {
        kind: ProviderKind::OrbistManaged,
        ..Destination::default()
    })
    .limits;
    for limit in &mut limits {
        limit.limit = 0;
    }
    limits
}

struct Login;
impl cloud::OidcClient for Login {
    fn authenticate(
        &self,
        issuer: Issuer,
        nonce: &[u8; 32],
    ) -> std::result::Result<cloud::Claims, Why> {
        Ok(cloud::Claims {
            issuer,
            nonce: *nonce,
            subject: "opaque".into(),
            audience: "orbist".into(),
            login: None,
            email: String::new(),
            expires: u64::MAX,
        })
    }
    fn discover(&self, _: &cloud::Subject) -> std::result::Result<Vec<Id>, Why> {
        Ok(vec![Id::new(2)?])
    }
}

#[test]
fn stock_runtime_builds_custody_marks_sync_and_mobile_state() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(folder.path()).unwrap();
    assert!(runtime.sync.is_some() && runtime.mobile.is_some());
    assert_eq!(runtime.providers.len(), 1);
    let base = folder.path().join("personal-cloud");
    for name in [
        "custody.vault",
        "custody.pin",
        "device.key",
        "marks",
        "local.store",
        "authority.json",
    ] {
        assert!(base.join(name).exists(), "{name}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in ["custody.vault", "device.key"] {
            let mode = fs::metadata(base.join(name)).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{name}");
        }
        let mode = fs::metadata(&base).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
    let pin = runtime.sync.as_ref().unwrap().1.pin();
    drop(runtime);
    let again = Runtime::open(folder.path()).unwrap();
    assert_eq!(again.sync.as_ref().unwrap().1.pin(), pin);
}

#[test]
fn stock_runtime_migrates_a_legacy_vault_once() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(folder.path()).unwrap();
    let (mut sync, keys, path) = runtime.sync.unwrap();
    let source = [(
        Category::Preferences,
        serde_json::json!({"name":"saved before the upgrade"}),
    )];
    sync.stage(
        &keys,
        Id::new(9).unwrap(),
        &source,
        &orbist_engine::execution::Scrubber::new([]).unwrap(),
    )
    .unwrap();
    let legacy_state = keys
        .legacy_protect_local(&serde_json::to_vec(&sync).unwrap())
        .unwrap();
    let vault = path.parent().unwrap().join("custody.vault");
    fs::write(&vault, keys.legacy_vault_record().unwrap()).unwrap();
    fs::write(&path, legacy_state).unwrap();
    drop((sync, keys));
    let migrated = Runtime::open(folder.path()).unwrap();
    assert_eq!(migrated.sync.as_ref().unwrap().0.status().pending, 1);
    let settled = fs::read(&vault).unwrap();
    assert!(settled.starts_with(b"orbist-custody-2"));
    drop(migrated);
    let reopened = Runtime::open(folder.path()).unwrap();
    assert_eq!(reopened.sync.as_ref().unwrap().0.status().pending, 1);
}

#[test]
fn stock_service_syncs_retries_and_restores_through_requests() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(folder.path()).unwrap();
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let retry = |service: &crate::service::Service, key: &str| {
        LocalRequest::RetrySync(Change::new(&current(service), Destination::default()))
            .keyed(key.into())
    };
    let first = retry(&service, "sync-1");
    let Reply::Sync(state) = call(&mut home, &mut service, first) else {
        panic!()
    };
    assert_eq!((state.pending, state.stalled), (0, None));
    assert!(matches!(state.last, Some((1, _))));
    let copy = service.cloud.providers[0]
        .1
        .latest_copy()
        .unwrap()
        .unwrap()
        .1;
    let view = current(&service);
    let proof = view
        .proof
        .expect("restore is unlocked after a confirmed copy");
    let preview = LocalRequest::PreviewRestore(Change::new(
        &view,
        RestoreRequest {
            copy: Id::new(1).unwrap(),
            proof,
        },
    ));
    let Reply::RecoveryPreview(preview) = call(&mut home, &mut service, preview) else {
        panic!()
    };
    assert_eq!(preview.revision, 1);
    let confirm = LocalRequest::ConfirmRestore(Change::new(&current(&service), preview.id))
        .keyed("confirm-1".into());
    assert_eq!(call(&mut home, &mut service, confirm), Reply::Restored(1));
    let restored = fs::read(folder.path().join("personal-cloud/restored-workspace")).unwrap();
    let restored: Vec<(Category, serde_json::Value)> = serde_json::from_slice(&restored).unwrap();
    assert!(restored.iter().any(|(c, _)| *c == Category::Preferences));
    let second = retry(&service, "sync-2");
    let Reply::Sync(state) = call(&mut home, &mut service, second) else {
        panic!()
    };
    assert!(matches!(state.last, Some((2, _))));
    let vault = service.cloud.vault.as_ref().unwrap();
    let pin = service.cloud.sync.as_ref().unwrap().1.pin();
    assert_eq!(vault.marks().unwrap().check(pin, &copy), Err(Why::Stale));
    let older = Confirmed::verified(pin, &vault.device().unwrap(), 1, 5, &copy).unwrap();
    let mut host = Recovery::with_marks(folder.path().join("replay"), pin, vault.marks().unwrap());
    assert_eq!(
        host.preview_restore(&older, &vault.device().unwrap(), 6)
            .map(|_| ()),
        Err(Why::Stale)
    );
    drop((home, service));
    let runtime = Runtime::open(folder.path()).unwrap();
    assert!(matches!(
        runtime.sync.as_ref().unwrap().0.last(),
        Some((2, _))
    ));
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let view = current(&service);
    let proof = view.proof.expect("restore unlocks again after a restart");
    let preview = LocalRequest::PreviewRestore(Change::new(
        &view,
        RestoreRequest {
            copy: Id::new(2).unwrap(),
            proof,
        },
    ));
    assert!(matches!(
        call(&mut home, &mut service, preview),
        Reply::RecoveryPreview(Preview { revision: 2, .. })
    ));
}

#[test]
fn stalled_copy_backs_off_and_advance_publishes_when_due() {
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    runtime.providers[0].0.limits = starved();
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let request = LocalRequest::RetrySync(Change::new(&current(&service), Destination::default()))
        .keyed("sync".into());
    let Reply::Sync(state) = call(&mut home, &mut service, request) else {
        panic!()
    };
    assert_eq!(state.stalled, Some(Why::Full(Resource::Storage)));
    assert_eq!(state.pending, 1);
    let at = state.retry_at.expect("a retry time");
    assert!(at > crate::view::millis() / 1000);
    assert_eq!(current(&service).sync.retry_at, Some(at));
    service.advance(&mut home);
    assert_eq!(current(&service).sync.last, None);
    service.cloud.providers[0].0.limits.clear();
    let (sync, _, _) = service.cloud.sync.as_mut().unwrap();
    assert!(!sync.due(at - 1));
    assert!(sync.due(at));
}

#[test]
fn advance_publishes_a_pending_copy_that_is_not_backing_off() {
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let (sync, keys, _) = runtime.sync.as_mut().unwrap();
    sync.stage(
        keys,
        Id::new(5).unwrap(),
        &[(Category::Preferences, serde_json::json!({"name":"queued"}))],
        &orbist_engine::execution::Scrubber::new([]).unwrap(),
    )
    .unwrap();
    let (mut home, mut service) = open_with(folder.path(), runtime);
    service.advance(&mut home);
    assert!(matches!(current(&service).sync.last, Some((1, _))));
    assert_eq!(current(&service).sync.pending, 0);
}

#[test]
fn receipts_are_keyed_by_the_authenticated_caller() {
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open_with(folder.path(), Runtime::default());
    let view = current(&service);
    let skip = LocalRequest::SignIn(Change::new(&view, SignInChoice::Skip)).keyed("same".into());
    let Reply::Identity(_) = call(&mut home, &mut service, skip.clone()) else {
        panic!()
    };
    let peer = Caller::named("peer").unwrap();
    let altered =
        LocalRequest::SignIn(Change::new(&view, SignInChoice::Google)).keyed("same".into());
    let reply = service
        .cloud
        .handle(&mut home, &altered, folder.path(), &peer);
    assert!(
        matches!(&reply, Reply::Refused { reason } if reason != "Operation id reused with different inputs"),
        "{reply:?}"
    );
    let owner = service
        .cloud
        .handle(&mut home, &skip, folder.path(), &Caller::owner());
    assert!(matches!(
        owner,
        Reply::Identity(IdentityView { skipped: true, .. })
    ));
    let keys: Vec<_> = home
        .records(orbist_store::Scope::Engine)
        .unwrap()
        .into_iter()
        .map(|r| r.key)
        .filter(|k| k.ends_with("/same"))
        .collect();
    assert_eq!(keys, ["personal-cloud/owner/same"]);
    assert!(Caller::named("").is_err());
    assert!(Caller::named("a/b").is_err());
}

#[test]
fn unsupported_protocol_version_gets_a_typed_refusal_and_keeps_settings() {
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open_with(folder.path(), Runtime::default());
    let view = current(&service);
    let update = Reply::Refused {
        reason: "Update Orbist before changing cloud settings".into(),
    };
    let mut future = Change::new(&view, SignInChoice::Skip);
    future.version += 1;
    assert_eq!(
        call(
            &mut home,
            &mut service,
            LocalRequest::SignIn(future).keyed("future".into())
        ),
        update
    );
    let mut past = Change::new(&view, PolicyChange::default());
    past.version = 0;
    assert_eq!(
        call(
            &mut home,
            &mut service,
            LocalRequest::SetSync(past).keyed("past".into())
        ),
        update
    );
    let mut plan = Change::new(&view, RouteChange::default());
    plan.version += 1;
    assert_eq!(
        call(&mut home, &mut service, LocalRequest::PlanCloud(plan)),
        update
    );
    assert_eq!(current(&service), view);
    let mut saved = view.clone();
    saved.version += 1;
    home.commit_with(None, &[put(STATE.into(), 1, &saved).unwrap()])
        .unwrap();
    assert_eq!(
        call(
            &mut home,
            &mut service,
            LocalRequest::CloudStatus(Id::default())
        ),
        update
    );
    let kept = home
        .records(orbist_store::Scope::Engine)
        .unwrap()
        .into_iter()
        .filter(|r| r.key.starts_with("personal-cloud/owner/"))
        .count();
    assert_eq!(kept, 0);
}

fn offer(
    runtime: &mut Runtime,
    device: Id,
    target: &str,
    role: &str,
) -> (Id, cloud::Recipient, PrivateKey) {
    let key = PrivateKey::generate();
    let public = serde_json::to_string(&key.public()).unwrap();
    let id = runtime
        .offer_device(device, &public, role, target, u64::MAX)
        .unwrap();
    (id, key.public(), key)
}

#[test]
fn phone_management_requires_opt_in_and_replays_one_revoke() {
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let device = Id::new(7).unwrap();
    let (challenge, recipient, _) = offer(&mut runtime, device, "phone-1", "reader");
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let mut phone = crate::phone::Phone {
        pin: "pin".into(),
        grant: "grant".into(),
        name: "manager".into(),
        system: orbist_protocol::PhoneSystem::Android,
        node: None,
        push: None,
        approve_identity: false,
    };
    let approval = [
        json!({"key":"approve-once","challenge":challenge.get().to_string(),"device":"7","revision":current(&service).revision}),
    ];
    assert!(
        service
            .phone_devices(&mut home, &phone, "inf:devices:approve", &approval)
            .is_err()
    );
    phone.approve_identity = true;
    service
        .phone_devices(&mut home, &phone, "inf:devices:approve", &approval)
        .unwrap();
    assert!(
        service
            .cloud
            .sync
            .as_ref()
            .unwrap()
            .1
            .lease(recipient, 1)
            .is_ok()
    );
    let revoke = [json!({"key":"lost-once","device":"7","revision":current(&service).revision})];
    let receipt = service
        .phone_devices(&mut home, &phone, "inf:devices:revoke", &revoke)
        .unwrap();
    let epoch = service.cloud.sync.as_ref().unwrap().1.epoch();
    assert_eq!(
        service
            .phone_devices(&mut home, &phone, "inf:devices:revoke", &revoke)
            .unwrap(),
        receipt
    );
    assert_eq!(service.cloud.sync.as_ref().unwrap().1.epoch(), epoch);
    assert!(
        service
            .cloud
            .sync
            .as_ref()
            .unwrap()
            .1
            .lease(recipient, 1)
            .is_err()
    );
    assert!(
        service
            .phone_devices(&mut home, &phone, "inf:devices:approve", &approval)
            .is_ok()
    );
    assert!(!service.cloud.phones.contains_key(&device));
}

#[test]
#[allow(clippy::too_many_lines)]
fn stock_service_approves_wraps_keys_and_revokes_devices() {
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let phone = Id::new(7).unwrap();
    let (challenge, recipient, _) = offer(&mut runtime, phone, "phone-1", "reader");
    let (writer_challenge, writer, _) = offer(&mut runtime, Id::new(8).unwrap(), "laptop", WRITER);
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let approve = |service: &crate::service::Service, device, challenge, key: &str| {
        LocalRequest::ApproveDevice(Change::new(
            &current(service),
            DeviceApproval { device, challenge },
        ))
        .keyed(key.into())
    };
    assert!(
        current(&service)
            .challenges
            .iter()
            .any(|c| c.id == challenge && c.target == "phone-1")
    );
    let wrong = approve(&service, Id::new(9).unwrap(), challenge, "wrong");
    assert!(matches!(
        call(&mut home, &mut service, wrong),
        Reply::Refused { .. }
    ));
    assert!(
        service
            .cloud
            .sync
            .as_ref()
            .unwrap()
            .1
            .lease(recipient, 1)
            .is_err()
    );
    let grant = approve(&service, phone, challenge, "approve-phone");
    assert_eq!(call(&mut home, &mut service, grant), Reply::Done);
    let keys = &service.cloud.sync.as_ref().unwrap().1;
    assert!(keys.lease(recipient, 1).is_ok());
    assert!(
        !current(&service)
            .challenges
            .iter()
            .any(|c| c.id == challenge)
    );
    assert!(current(&service).devices.iter().any(|d| d.id == phone));
    let again = approve(&service, phone, challenge, "approve-again");
    assert!(matches!(
        call(&mut home, &mut service, again),
        Reply::Refused { .. }
    ));
    let writer_grant = approve(
        &service,
        Id::new(8).unwrap(),
        writer_challenge,
        "approve-writer",
    );
    assert_eq!(call(&mut home, &mut service, writer_grant), Reply::Done);
    assert!(
        service
            .cloud
            .sync
            .as_ref()
            .unwrap()
            .1
            .signer_grant(writer)
            .is_ok()
    );
    let saved = fs::read(folder.path().join("personal-cloud/custody.vault")).unwrap();
    let pin = service.cloud.sync.as_ref().unwrap().1.pin();
    let reloaded = cloud::Custody::from_vault(pin, &saved).unwrap();
    assert!(reloaded.lease(recipient, 1).is_ok());
    service
        .cloud
        .phones
        .get_mut(&phone)
        .unwrap()
        .queue("ask-1", orbist_mobile::outbox::Action::Ask("check".into()))
        .unwrap();
    let deliver =
        LocalRequest::QueueMobile(Change::new(&current(&service), phone)).keyed("deliver".into());
    assert_eq!(call(&mut home, &mut service, deliver), Reply::Done);
    assert_eq!(
        service.cloud.mobile.as_ref().unwrap().0.applied().count(),
        1
    );
    let before = service.cloud.sync.as_ref().unwrap().1.epoch();
    let revoke =
        LocalRequest::RevokeDevice(Change::new(&current(&service), phone)).keyed("revoke".into());
    assert_eq!(call(&mut home, &mut service, revoke), Reply::Done);
    let keys = &service.cloud.sync.as_ref().unwrap().1;
    assert!(!current(&service).devices.iter().any(|d| d.id == phone));
    assert!(keys.epoch() > before);
    assert!(keys.lease(recipient, 1).is_err());
    assert!(!service.cloud.phones.contains_key(&phone));
    let unknown = LocalRequest::RevokeDevice(Change::new(&current(&service), phone))
        .keyed("revoke-again".into());
    assert!(matches!(
        call(&mut home, &mut service, unknown),
        Reply::Refused { .. }
    ));
    drop((home, service));
    let mut reopened = Runtime::open(folder.path()).unwrap();
    assert!(
        reopened
            .offer_device(
                Id::new(10).unwrap(),
                &serde_json::to_string(&recipient).unwrap(),
                "reader",
                "renamed",
                u64::MAX
            )
            .is_err()
    );
    assert!(
        reopened
            .offer_device(
                phone,
                &serde_json::to_string(&PrivateKey::generate().public()).unwrap(),
                "reader",
                "replacement",
                u64::MAX
            )
            .is_err()
    );
    assert!(!reopened.phones.contains_key(&phone));
    assert!(reopened.phones.contains_key(&Id::new(8).unwrap()));
    assert!(
        reopened
            .sync
            .as_ref()
            .unwrap()
            .1
            .lease(recipient, 1)
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stock_service_signs_in_syncs_retries_and_restores_against_a_fake_remote() {
    use crate::testing::Embedded;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    let ask =
        |request: LocalRequest| async move { crate::local::call(path, &request).await.unwrap() };
    let view = |reply| match reply {
        Reply::Cloud(view) => *view,
        other => panic!("{other:?}"),
    };
    let mut runtime = Runtime::open(path).unwrap();
    runtime.login = Some(Box::new(Login));
    runtime.providers[0].0.limits = starved();
    let service =
        Embedded::start_with_cloud(path, orbist_engine::execution::Programs::none(), runtime)
            .unwrap();
    let first = view(ask(LocalRequest::CloudStatus(Id::default())).await);
    let signed =
        ask(LocalRequest::SignIn(Change::new(&first, SignInChoice::Google)).keyed("login".into()))
            .await;
    assert_eq!(
        signed,
        Reply::Identity(IdentityView {
            skipped: false,
            issuer: Some(Issuer::Google),
            subject: Some("opaque".into()),
            display_name: Some("opaque".into()),
            locked: vec![Id::new(2).unwrap()],
        })
    );
    let status = view(ask(LocalRequest::CloudStatus(Id::default())).await);
    let stalled = ask(
        LocalRequest::RetrySync(Change::new(&status, Destination::default()))
            .keyed("retry-1".into()),
    )
    .await;
    let Reply::Sync(stalled) = stalled else {
        panic!("{stalled:?}")
    };
    assert_eq!(stalled.stalled, Some(Why::Full(Resource::Storage)));
    assert!(stalled.retry_at.is_some());
    assert_eq!(stalled.pending, 1);
    drop(service);
    let mut runtime = Runtime::open(path).unwrap();
    runtime.login = Some(Box::new(Login));
    let service =
        Embedded::start_with_cloud(path, orbist_engine::execution::Programs::none(), runtime)
            .unwrap();
    let status = view(ask(LocalRequest::CloudStatus(Id::default())).await);
    assert_eq!(status.sync.pending, 1);
    assert_eq!(signed, Reply::Identity(status.identity.clone()));
    assert_eq!(status.proof, None);
    let healthy = ask(
        LocalRequest::RetrySync(Change::new(&status, Destination::default()))
            .keyed("retry-2".into()),
    )
    .await;
    let Reply::Sync(healthy) = healthy else {
        panic!("{healthy:?}")
    };
    assert!(matches!(healthy.last, Some((1, _))));
    assert_eq!(
        (healthy.pending, healthy.stalled, healthy.retry_at),
        (0, None, None)
    );
    let status = view(ask(LocalRequest::CloudStatus(Id::default())).await);
    let proof = status.proof.expect("unlocked after the confirmed copy");
    let preview = ask(LocalRequest::PreviewRestore(Change::new(
        &status,
        RestoreRequest {
            copy: Id::new(1).unwrap(),
            proof,
        },
    )))
    .await;
    let Reply::RecoveryPreview(preview) = preview else {
        panic!("{preview:?}")
    };
    let status = view(ask(LocalRequest::CloudStatus(Id::default())).await);
    let restored =
        ask(LocalRequest::ConfirmRestore(Change::new(&status, preview.id)).keyed("restore".into()))
            .await;
    assert_eq!(restored, Reply::Restored(1));
    assert!(path.join("personal-cloud/restored-workspace").exists());
    drop(service);
}

#[test]
fn caller_roles_limit_personal_cloud_requests() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(folder.path()).unwrap();
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let view = current(&service);
    let phone = Caller::remote("phone-fingerprint", orbist_protocol::Role::Phone);
    let desktop = Caller::remote("desktop-fingerprint", orbist_protocol::Role::Worker);
    let restore = LocalRequest::ConfirmRestore(Change::new(&view, Id::default()));
    let migrate = LocalRequest::ResumeMove(Change::new(&view, Id::default()));
    let sign = LocalRequest::SignIn(Change::new(&view, SignInChoice::GitHub));
    let revoke = LocalRequest::RevokeDevice(Change::new(&view, Id::default()));
    for caller in [&phone, &desktop] {
        for request in [&restore, &migrate, &sign, &revoke] {
            let keyed = request.clone().keyed("denied".into());
            for asked in [request, &keyed] {
                let reply = service
                    .cloud
                    .handle(&mut home, asked, folder.path(), caller);
                assert_eq!(
                    reply,
                    Reply::Refused {
                        reason: REFUSED.into()
                    }
                );
            }
        }
    }
    let status = LocalRequest::CloudStatus(Id::default());
    let reply = service
        .cloud
        .handle(&mut home, &status, folder.path(), &phone);
    assert_eq!(
        reply,
        Reply::Refused {
            reason: REFUSED.into()
        }
    );
    let Reply::Cloud(seen) = service
        .cloud
        .handle(&mut home, &status, folder.path(), &desktop)
    else {
        panic!()
    };
    assert_eq!(seen.proof, None);
    let health = LocalRequest::DeviceHealth(Id::default());
    let reply = service
        .cloud
        .handle(&mut home, &health, folder.path(), &phone);
    assert!(!matches!(&reply, Reply::Refused { reason } if reason == REFUSED));
    let no_receipt = home
        .records(orbist_store::Scope::Engine)
        .unwrap()
        .iter()
        .any(|r| r.key.ends_with("/denied"));
    assert!(!no_receipt);
}

#[test]
fn two_callers_do_not_share_operation_keys() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(folder.path()).unwrap();
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let view = current(&service);
    let a = Caller::remote("desktop-a", orbist_protocol::Role::Worker);
    let b = Caller::remote("desktop-b", orbist_protocol::Role::Coordinator);
    assert_ne!(a, b);
    let retry =
        LocalRequest::RetrySync(Change::new(&view, Destination::default())).keyed("same".into());
    let first = service.cloud.handle(&mut home, &retry, folder.path(), &a);
    let view = service.cloud.read(&mut home).unwrap();
    let retry_b =
        LocalRequest::RetrySync(Change::new(&view, Destination::default())).keyed("same".into());
    let second = service.cloud.handle(&mut home, &retry_b, folder.path(), &b);
    assert!(
        matches!(first, Reply::Sync(_)) && matches!(second, Reply::Sync(_)),
        "{first:?} {second:?}"
    );
    let keys: Vec<_> = home
        .records(orbist_store::Scope::Engine)
        .unwrap()
        .into_iter()
        .map(|r| r.key)
        .filter(|k| k.ends_with("/same"))
        .collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert_ne!(keys[0], keys[1]);
    assert!(
        keys.iter()
            .all(|k| k.starts_with("personal-cloud/desktop-"))
    );
}

#[test]
fn restart_in_the_middle_of_an_approval_keeps_the_challenge() {
    use orbist_mobile::outbox::{Action, Status};

    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let phone = Id::new(7).unwrap();
    let (challenge, recipient, _) = offer(&mut runtime, phone, "phone-1", "reader");
    assert!(fs::metadata(folder.path().join("personal-cloud/challenges.json")).is_ok());
    drop(runtime);
    let reopened = Runtime::open(folder.path()).unwrap();
    assert_eq!(
        reopened.challenges.get(&challenge).map(|c| c.0),
        Some(phone)
    );
    let (mut home, mut service) = open_with(folder.path(), reopened);
    let approve = LocalRequest::ApproveDevice(Change::new(
        &current(&service),
        DeviceApproval {
            device: phone,
            challenge,
        },
    ))
    .keyed("approve-after-restart".into());
    assert_eq!(call(&mut home, &mut service, approve), Reply::Done);
    assert!(
        service
            .cloud
            .sync
            .as_ref()
            .unwrap()
            .1
            .lease(recipient, 1)
            .is_ok()
    );
    service
        .cloud
        .phones
        .get_mut(&phone)
        .unwrap()
        .queue("ask-1", Action::Ask("check".into()))
        .unwrap();
    drop((home, service));
    let again = Runtime::open(folder.path()).unwrap();
    assert!(again.phones.contains_key(&phone));
    assert_eq!(again.phones[&phone].status("ask-1"), Some(Status::Pending));
    assert_eq!(
        again.mobile_devices.get(&phone).map(String::as_str),
        Some("phone-1")
    );
    let revoke_folder = again;
    let (mut home, mut service) = open_with(folder.path(), revoke_folder);
    let revoke = LocalRequest::RevokeDevice(Change::new(&current(&service), phone))
        .keyed("revoke-after-restart".into());
    assert_eq!(call(&mut home, &mut service, revoke), Reply::Done);
    drop((home, service));
    let last = Runtime::open(folder.path()).unwrap();
    assert!(last.challenges.is_empty());
    assert!(last.phones.is_empty());
}

#[test]
fn legacy_state_without_challenges_opens_empty() {
    let folder = tempfile::tempdir().unwrap();
    drop(Runtime::open(folder.path()).unwrap());
    let runtime = Runtime::open(folder.path()).unwrap();
    assert!(runtime.challenges.is_empty());
}

#[test]
fn revoking_a_writer_rotates_the_signer_and_keeps_the_pin() {
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let writer = Id::new(8).unwrap();
    let (challenge, recipient, _) = offer(&mut runtime, writer, "laptop", WRITER);
    let pin = runtime.sync.as_ref().unwrap().1.pin();
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let approve = LocalRequest::ApproveDevice(Change::new(
        &current(&service),
        DeviceApproval {
            device: writer,
            challenge,
        },
    ))
    .keyed("approve".into());
    assert_eq!(call(&mut home, &mut service, approve), Reply::Done);
    let before = service
        .cloud
        .sync
        .as_ref()
        .unwrap()
        .1
        .seal(1, 0, b"one")
        .unwrap();
    let revoke =
        LocalRequest::RevokeDevice(Change::new(&current(&service), writer)).keyed("revoke".into());
    assert_eq!(call(&mut home, &mut service, revoke), Reply::Done);
    let keys = &service.cloud.sync.as_ref().unwrap().1;
    assert_eq!(keys.pin(), pin);
    assert!(keys.signer_grant(recipient).is_err());
    let after = keys.seal(2, 1, b"two").unwrap();
    assert_eq!(pin.revision(&before).unwrap(), 1);
    assert_eq!(pin.revision(&after).unwrap(), 2);
    drop((home, service));
    let reopened = Runtime::open(folder.path()).unwrap();
    let keys = &reopened.sync.as_ref().unwrap().1;
    assert_eq!(keys.pin(), pin);
    assert!(keys.can_sign());
    assert_eq!(pin.revision(&keys.seal(2, 1, b"two").unwrap()).unwrap(), 2);
}

struct Peer {
    keys: cloud::Custody,
    sync: orbist_engine::personal_cloud::Sync,
}

impl Peer {
    fn join(runtime: &mut Runtime) -> Self {
        let device = PrivateKey::generate();
        let owner = &mut runtime.sync.as_mut().unwrap().1;
        owner.authorize_writer(device.public()).unwrap();
        let mut keys =
            cloud::Custody::from_vault(owner.pin(), &owner.reader_record().unwrap()).unwrap();
        keys.accept_signer(&device, &owner.signer_grant(device.public()).unwrap())
            .unwrap();
        Self {
            sync: orbist_engine::personal_cloud::Sync::new(
                Destination::default(),
                keys.pin().workspace,
            ),
            keys,
        }
    }

    fn publish(
        &mut self,
        runtime: &Runtime,
        operation: u64,
        source: &[(Category, Value)],
        now: u64,
    ) {
        let (service, store) = &runtime.providers[0];
        let (id, bytes) = store.latest_copy().unwrap().unwrap();
        if self.keys.pin().revision(&bytes).unwrap() > self.sync.base() {
            self.sync.observe(&self.keys, (id, &bytes), now).unwrap();
        }
        let scrub = orbist_engine::execution::Scrubber::new([]).unwrap();
        self.sync
            .stage(&self.keys, Id::new(operation).unwrap(), source, &scrub)
            .unwrap();
        self.sync.retry(&self.keys, service, store, now).unwrap();
    }
}

fn open_copy(runtime: &Runtime, revision: u64) -> Vec<(Category, Value)> {
    let (_, keys, _) = runtime.sync.as_ref().unwrap();
    let (_, bytes) = runtime.providers[0].1.latest_copy().unwrap().unwrap();
    let proof = runtime.vault.as_ref().unwrap().device().unwrap();
    serde_json::from_slice(&keys.pin().open(&proof, revision, &bytes).unwrap()).unwrap()
}

#[test]
#[allow(clippy::too_many_lines)]
fn two_devices_edit_offline_then_the_stock_sync_merges_and_resolves() {
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let mut peer = Peer::join(&mut runtime);
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let retry = |service: &crate::service::Service, key: &str| {
        LocalRequest::RetrySync(Change::new(&current(service), Destination::default()))
            .keyed(key.into())
    };
    let set = |service: &crate::service::Service, retention: u32, key: &str| {
        let mut policy = current(service).sync.policy;
        policy.retention = retention;
        LocalRequest::SetSync(Change::new(&current(service), policy)).keyed(key.into())
    };
    let first = retry(&service, "one");
    let Reply::Sync(state) = call(&mut home, &mut service, first) else {
        panic!()
    };
    assert!(matches!(state.last, Some((1, _))));

    let policy = |scope: &str| {
        (
            Category::Policies,
            json!({"name":"sync-retention","scope":scope,"enabled":true}),
        )
    };
    let preferences = |theme: &str| {
        (
            Category::Preferences,
            json!({"name":"personal-cloud","enabled":true,"theme":theme}),
        )
    };
    let request = set(&service, 5, "offline-a");
    assert!(matches!(
        call(&mut home, &mut service, request),
        Reply::Sync(_)
    ));
    peer.publish(
        &service.cloud,
        700,
        &[preferences("dark"), policy("10")],
        100,
    );
    let merged = retry(&service, "two");
    let Reply::Sync(state) = call(&mut home, &mut service, merged) else {
        panic!()
    };
    assert_eq!((state.pending, state.stalled), (0, None));
    assert!(matches!(state.last, Some((3, _))));
    let landed = open_copy(&service.cloud, 3);
    let value = |category| {
        landed
            .iter()
            .find(|(c, _)| *c == category)
            .unwrap()
            .1
            .clone()
    };
    assert_eq!(value(Category::Preferences)["theme"], "dark");
    assert_eq!(value(Category::Policies)["scope"], "5");

    let request = set(&service, 7, "offline-b");
    assert!(matches!(
        call(&mut home, &mut service, request),
        Reply::Sync(_)
    ));
    peer.publish(
        &service.cloud,
        701,
        &[preferences("dark"), policy("3")],
        200,
    );
    let held = retry(&service, "three");
    let Reply::Sync(state) = call(&mut home, &mut service, held) else {
        panic!()
    };
    assert_eq!((state.pending, state.stalled), (1, Some(Why::Conflict)));
    assert!(matches!(state.last, Some((3, _))));

    let Reply::SyncConflicts(view) = call(
        &mut home,
        &mut service,
        LocalRequest::SyncConflicts(Id::default()),
    ) else {
        panic!()
    };
    assert_eq!(view.version, VERSION);
    assert_eq!(view.remote, Some(4));
    assert_eq!(view.conflicts.len(), 1);
    assert_eq!(view.conflicts[0].field, "scope");
    assert_eq!(view.conflicts[0].ours, Some(json!("7")));
    assert_eq!(view.conflicts[0].theirs, Some(json!("3")));

    let choose = |service: &crate::service::Service, side, field: &str, key: &str| {
        LocalRequest::ResolveConflicts(Change::new(
            &current(service),
            orbist_protocol::cloud::ConflictResolution {
                choices: vec![orbist_protocol::cloud::ConflictChoice {
                    category: Category::Policies,
                    field: field.into(),
                    side,
                }],
            },
        ))
        .keyed(key.into())
    };
    let wrong = choose(
        &service,
        orbist_protocol::cloud::Side::Ours,
        "other",
        "wrong",
    );
    assert!(matches!(
        call(&mut home, &mut service, wrong),
        Reply::Refused { .. }
    ));
    let theirs = choose(
        &service,
        orbist_protocol::cloud::Side::Theirs,
        "scope",
        "resolve",
    );
    let Reply::Sync(state) = call(&mut home, &mut service, theirs) else {
        panic!()
    };
    assert_eq!((state.pending, state.stalled), (0, None));
    assert!(matches!(state.last, Some((5, _))));
    let landed = open_copy(&service.cloud, 5);
    assert_eq!(
        landed
            .iter()
            .find(|(c, _)| *c == Category::Policies)
            .unwrap()
            .1["scope"],
        "3"
    );
    let Reply::SyncConflicts(done) = call(
        &mut home,
        &mut service,
        LocalRequest::SyncConflicts(Id::default()),
    ) else {
        panic!()
    };
    assert_eq!(done.conflicts, []);
    let ours = choose(
        &service,
        orbist_protocol::cloud::Side::Ours,
        "scope",
        "again",
    );
    assert!(matches!(
        call(&mut home, &mut service, ours),
        Reply::Refused { .. }
    ));
}

#[test]
fn account_kit_is_sealed_at_rest_and_exported_once_per_request() {
    use super::vault::KitConsent;
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let path = folder.path().join("personal-cloud/account-kit.sealed");
    let sealed = fs::read(&path).unwrap();
    let recovery = runtime.sync.as_ref().unwrap().1.reader_record().unwrap();
    assert!(!recovery.is_empty());
    let yes = KitConsent { kept_offline: true };
    let no = KitConsent {
        kept_offline: false,
    };

    let first = runtime.request_kit_export().unwrap();
    assert_eq!(
        runtime.export_account_kit(first, &no).map(|_| ()),
        Err("Confirm the kit will be kept offline")
    );
    let second = runtime.request_kit_export().unwrap();
    let kit = runtime.export_account_kit(second, &yes).unwrap();
    assert!(!sealed.windows(32).any(|w| w == &kit[..]));
    assert_ne!(*kit, [0; 32]);
    let spent = runtime.request_kit_export().unwrap();
    assert_eq!(runtime.kit_requests.len(), 1);
    let again = runtime.export_account_kit(spent, &yes).unwrap();
    assert_eq!(*again, *kit);
    assert!(runtime.kit_requests.is_empty());
    drop(runtime);

    let mut reopened = Runtime::open(folder.path()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), sealed);
    let request = reopened.request_kit_export().unwrap();
    assert_eq!(*reopened.export_account_kit(request, &yes).unwrap(), *kit);
    assert_eq!(
        reopened.retire_account_kit(&no),
        Err("Confirm the kit is stored offline first")
    );
    reopened.retire_account_kit(&yes).unwrap();
    assert!(!path.exists());
    assert!(reopened.request_kit_export().is_err());
    drop(reopened);
    let last = Runtime::open(folder.path()).unwrap();
    assert!(!path.exists());
    drop(last);
}

#[test]
fn account_kit_unlocks_a_recovery_of_the_synced_copy() {
    use super::vault::KitConsent;
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let request = runtime.request_kit_export().unwrap();
    let kit = runtime
        .export_account_kit(request, &KitConsent { kept_offline: true })
        .unwrap();
    let account = PrivateKey::from_vault(&kit[..]).unwrap();
    let keys = &runtime.sync.as_ref().unwrap().1;
    let sealed = keys.seal(1, 0, b"synced").unwrap();
    assert_eq!(&*keys.pin().open(&account, 1, &sealed).unwrap(), b"synced");
}
