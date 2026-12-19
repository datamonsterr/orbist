#![allow(clippy::unwrap_used, clippy::panic)]

use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_fleet::{Coordinator, Device, Liveness, SessionError, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{
    AttemptState, DeviceKey, NodeKey, PeerIdentity, Refusal, Role, TailnetId, Timestamp,
};
use orbist_store::{Change, Record, Scope, Store};

const LATER: Timestamp = Timestamp(1_000_000);

fn identity(name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId("acme".into()),
        device_name: name.into(),
    }
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([100, 64, 0, last], 4100))
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orbist-fleet-{name}-{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    dir.join("orbist.redb")
}

fn coordinator(home: &MemoryTransport, path: &Path) -> Coordinator {
    let store = Store::open(path).unwrap();
    Coordinator::restore(home.local_identity().clone(), home.local_address(), store).unwrap()
}

async fn sync(
    coordinator: &mut Coordinator,
    home: &MemoryTransport,
    device: &mut Device,
    transport: &MemoryTransport,
) -> Result<(), SessionError> {
    exchange(coordinator, home, device, transport, Timestamp(1)).await
}

#[tokio::test]
async fn consumed_credentials_revocations_and_bindings_survive_restart() {
    let path = scratch("restart");
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let box_transport = network.bind(identity("box"), address(2));
    let lost_transport = network.bind(identity("lost"), address(3));
    let mut box_device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    let mut lost_device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    let attempt = AttemptRef {
        task_id: TaskId("ORB-1".into()),
        attempt_id: AttemptId("1".into()),
    };

    let mut before = coordinator(&home, &path);
    let consumed = before.issue_offer("box", Role::Worker, LATER).unwrap();
    box_device.accept_offer(consumed.clone());
    sync(&mut before, &home, &mut box_device, &box_transport)
        .await
        .unwrap();
    lost_device.accept_offer(before.issue_offer("lost", Role::Worker, LATER).unwrap());
    sync(&mut before, &home, &mut lost_device, &lost_transport)
        .await
        .unwrap();
    before
        .assign(&box_transport.local_identity().node_key, attempt.clone())
        .unwrap();
    sync(&mut before, &home, &mut box_device, &box_transport)
        .await
        .unwrap();
    before
        .revoke(&lost_transport.local_identity().node_key)
        .unwrap();
    drop(before);

    let mut after = coordinator(&home, &path);
    assert_eq!(
        after.assignment(&attempt).unwrap().state,
        AttemptState::Running
    );
    assert_eq!(
        after
            .status(&lost_transport.local_identity().node_key, Timestamp(1))
            .unwrap()
            .liveness,
        Liveness::Revoked
    );
    assert!(matches!(
        sync(&mut after, &home, &mut lost_device, &lost_transport).await,
        Err(SessionError::Refused {
            reason: Refusal::Revoked,
            ..
        })
    ));

    let thief_transport = network.bind(identity("thief"), address(4));
    let mut thief = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    thief.accept_offer(consumed);
    assert!(matches!(
        sync(&mut after, &home, &mut thief, &thief_transport).await,
        Err(SessionError::Refused {
            reason: Refusal::CredentialReused,
            ..
        })
    ));
    sync(&mut after, &home, &mut box_device, &box_transport)
        .await
        .unwrap();
}

#[tokio::test]
async fn stored_credentials_hold_no_secret() {
    let path = scratch("secret");
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let mut running = coordinator(&home, &path);
    let offer = running.issue_offer("box", Role::Worker, LATER).unwrap();
    drop(running);

    let export = Store::open(&path)
        .unwrap()
        .export(&[Scope::Credentials])
        .unwrap();
    let text = serde_json::to_string(&export).unwrap();
    assert!(!text.contains(&serde_json::to_string(&offer.secret).unwrap()));
}
#[tokio::test]
async fn records_and_an_assignment_commit_together_or_not_at_all() {
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let transport = network.bind(identity("box"), address(2));
    let path = scratch("together");
    let mut coordinator = coordinator(&home, &path);
    let mut device = Device::new(DeviceKey::generate().unwrap(), Role::Worker);
    device.accept_offer(coordinator.issue_offer("box", Role::Worker, LATER).unwrap());
    sync(&mut coordinator, &home, &mut device, &transport)
        .await
        .unwrap();
    let record = [Change::Put(Record {
        scope: Scope::Engine,
        key: "r1".into(),
        updated_at: 0,
        value: "receipt".into(),
    })];
    let attempt = AttemptRef {
        task_id: TaskId("t".into()),
        attempt_id: AttemptId("1".into()),
    };
    let ghost = NodeKey("ghost".into());
    assert_eq!(
        coordinator.commit_with(Some((&ghost, attempt.clone())), &record),
        Err(Refusal::NotEnrolled)
    );
    assert_eq!(coordinator.records(Scope::Engine).unwrap(), []);
    let node = &transport.local_identity().node_key;
    coordinator
        .commit_with(Some((node, attempt.clone())), &record)
        .unwrap();
    drop(coordinator);

    let coordinator = self::coordinator(&home, &path);
    assert_eq!(coordinator.records(Scope::Engine).unwrap().len(), 1);
    assert!(coordinator.assignment(&attempt).is_some());
}
