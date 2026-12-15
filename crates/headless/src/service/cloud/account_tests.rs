use super::{
    CloudView, Destination, Id, ProviderKind, Reply, Resource, Runtime, STATE,
    account::{copy_id, reserve_copy, settle_copy},
    cloud,
    mobile::WRITER,
    put,
};
use crate::service::tests::{call, open_with};
use orbist_cloud::PrivateKey;
use orbist_engine::inventory::MachineAdapter;
use orbist_protocol::LocalRequest;
use orbist_protocol::cloud::{Change, DeviceApproval};

fn managed() -> Destination {
    Destination {
        kind: ProviderKind::OrbistManaged,
        instance: Id::new(2).unwrap(),
    }
}

fn fresh(home: &mut orbist_fleet::Coordinator, service: &mut crate::service::Service) -> CloudView {
    match call(home, service, LocalRequest::CloudStatus(Id::default())) {
        Reply::Cloud(view) => *view,
        other => panic!("expected a cloud view, got {other:?}"),
    }
}

fn offer(runtime: &mut Runtime, device: u64, target: &str, role: &str) -> (Id, Id) {
    let key = PrivateKey::generate();
    let public = serde_json::to_string(&key.public()).unwrap();
    let device = Id::new(device).unwrap();
    (
        runtime
            .offer_device(device, &public, role, target, u64::MAX)
            .unwrap(),
        device,
    )
}

fn approve(view: &CloudView, device: Id, challenge: Id, key: &str) -> LocalRequest {
    LocalRequest::Keyed {
        key: key.into(),
        request: Box::new(LocalRequest::ApproveDevice(Change::new(
            view,
            DeviceApproval { device, challenge },
        ))),
    }
}

fn refused(reply: &Reply) -> &str {
    match reply {
        Reply::Refused { reason } => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn managed_account_limits_block_excess_pairing_and_free_slots_on_removal() {
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let phones: Vec<_> = (1..=3)
        .map(|n| offer(&mut runtime, 10 + n, &format!("phone-{n}"), "reader"))
        .collect();
    let (computer, computer_device) = offer(&mut runtime, 20, "laptop", WRITER);
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let mut view = fresh(&mut home, &mut service);
    view.routes.primary = managed();
    view.sync.destination = managed();
    view.revision = 1;
    home.commit_with(None, &[put(STATE.into(), 1, &view).unwrap()])
        .unwrap();

    for (n, (challenge, device)) in phones.iter().enumerate().take(2) {
        let view = fresh(&mut home, &mut service);
        let request = approve(&view, *device, *challenge, &format!("phone-{n}"));
        assert_eq!(call(&mut home, &mut service, request), Reply::Done);
    }
    let ledger = service.cloud.ledger.as_ref().unwrap();
    assert_eq!(ledger.usage(cloud::Resource::Phones).unwrap().used, 2);

    let (challenge, device) = phones[2];
    let view = fresh(&mut home, &mut service);
    let third = approve(&view, device, challenge, "phone-3");
    let blocked = call(&mut home, &mut service, third);
    assert!(refused(&blocked).starts_with("Phone limit reached"));
    assert!(!service.cloud.phones.contains_key(&device));
    let ledger = service.cloud.ledger.as_ref().unwrap();
    assert_eq!(ledger.usage(cloud::Resource::Phones).unwrap().used, 2);
    assert!(
        !ledger
            .holds(cloud::Resource::Phones, device, Id::default())
            .unwrap()
    );

    let view = fresh(&mut home, &mut service);
    let phone_limit = view
        .effective
        .iter()
        .flat_map(|e| &e.limits)
        .find(|u| u.resource == Resource::Phones)
        .unwrap();
    assert_eq!((phone_limit.used, phone_limit.limit), (2, 2));

    let view = fresh(&mut home, &mut service);
    let computer_request = approve(&view, computer_device, computer, "laptop");
    assert_eq!(call(&mut home, &mut service, computer_request), Reply::Done);
    let ledger = service.cloud.ledger.as_ref().unwrap();
    assert_eq!(ledger.usage(cloud::Resource::Computers).unwrap().used, 1);

    let (_, first) = phones[0];
    let revoke = LocalRequest::Keyed {
        key: "revoke-first".into(),
        request: Box::new(LocalRequest::RevokeDevice(Change::new(
            &fresh(&mut home, &mut service),
            first,
        ))),
    };
    assert_eq!(call(&mut home, &mut service, revoke), Reply::Done);
    assert_eq!(
        service
            .cloud
            .ledger
            .as_ref()
            .unwrap()
            .usage(cloud::Resource::Phones)
            .unwrap()
            .used,
        1
    );
    let view = fresh(&mut home, &mut service);
    let again = approve(&view, device, challenge, "phone-3-again");
    let retry = call(&mut home, &mut service, again);
    assert_eq!(retry, Reply::Done);
}

#[test]
fn local_primary_leaves_the_managed_ledger_untouched() {
    let folder = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(folder.path()).unwrap();
    let (challenge, device) = offer(&mut runtime, 11, "phone-1", "reader");
    let (mut home, mut service) = open_with(folder.path(), runtime);
    let view = fresh(&mut home, &mut service);
    let request = approve(&view, device, challenge, "phone-1");
    assert_eq!(call(&mut home, &mut service, request), Reply::Done);
    let ledger = service.cloud.ledger.as_ref().unwrap();
    assert_eq!(ledger.usage(cloud::Resource::Phones).unwrap().used, 0);
}

#[test]
fn storage_is_reserved_before_publish_and_released_when_the_copy_fails() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(folder.path()).unwrap();
    let mut view = initial_view();
    view.routes.primary = managed();
    view.sync.destination = managed();
    let ledger = runtime.ledger.as_ref().unwrap();
    let store = &runtime.providers[0].1;

    let small = vec![1; 10];
    let id = reserve_copy(Some(ledger), &view, &small).unwrap().unwrap();
    assert_eq!(id, copy_id(&small).unwrap());
    assert_eq!(reserve_copy(Some(ledger), &view, &small).unwrap(), Some(id));
    assert_eq!(ledger.usage(cloud::Resource::Storage).unwrap().used, 10);

    settle_copy(Some(ledger), store, Some(id), false);
    assert_eq!(ledger.usage(cloud::Resource::Storage).unwrap().used, 0);

    let huge = vec![2; 100_000_001];
    let refusal = reserve_copy(Some(ledger), &view, &huge).unwrap_err();
    assert!(refusal.starts_with("Managed storage is full"));
    assert_eq!(ledger.usage(cloud::Resource::Storage).unwrap().used, 0);

    let mut local = view.clone();
    local.routes.primary = Destination::default();
    assert_eq!(reserve_copy(Some(ledger), &local, &huge).unwrap(), None);
    assert_eq!(reserve_copy(None, &view, &huge).unwrap(), None);
}

fn initial_view() -> CloudView {
    super::initial()
}

#[test]
fn opening_the_runtime_wires_the_host_inventory_adapter() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(folder.path()).unwrap();
    let (scanner, adapter) = runtime.inventory.as_ref().unwrap();
    assert!(!scanner.is_watching());
    let expected = if cfg!(windows) {
        orbist_engine::inventory::Platform::Windows
    } else if cfg!(target_os = "macos") {
        orbist_engine::inventory::Platform::MacOs
    } else {
        orbist_engine::inventory::Platform::Linux
    };
    assert_eq!(adapter.platform(), expected);
}
