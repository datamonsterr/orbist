#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::net::SocketAddr;

use common::{links, replica, scratch, topology};
use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_fleet::{Coordinator, Device, Link, Replicated, SessionError, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{
    DeviceKey, HomePin, NodeKey, PeerIdentity, Refusal, Role, TailnetId, Timestamp,
};
use orbist_store::Store;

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

fn attempt() -> AttemptRef {
    AttemptRef {
        task_id: TaskId("ORB-1".into()),
        attempt_id: AttemptId("1".into()),
    }
}

fn worker(ledger: &std::path::Path) -> Device {
    Device::persistent(
        DeviceKey::from_secret(&[7; 32]),
        Role::Worker,
        Store::open(ledger).unwrap(),
    )
    .unwrap()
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
async fn a_restarted_worker_never_reruns_an_attempt() {
    let ledger = scratch("ledger").join("ledger.redb");
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let transport = network.bind(identity("box"), address(2));
    let mut coordinator = Coordinator::new(identity("home"), address(1));
    let offer = coordinator
        .issue_offer("box", Role::Worker, Timestamp(1000))
        .unwrap();

    let mut device = worker(&ledger);
    device.accept_offer(offer.clone());
    sync(&mut coordinator, &home, &mut device, &transport)
        .await
        .unwrap();
    coordinator
        .assign(&transport.local_identity().node_key, attempt())
        .unwrap();
    sync(&mut coordinator, &home, &mut device, &transport)
        .await
        .unwrap();
    assert_eq!(device.executions(), 1);
    drop(device);

    let mut device = worker(&ledger);
    device.accept_offer(offer);
    sync(&mut coordinator, &home, &mut device, &transport)
        .await
        .unwrap();
    assert!(device.attempt(&attempt()).is_some());
    assert_eq!(device.executions(), 0);
}

#[tokio::test]
async fn a_promoted_standby_keeps_trust_and_workers_refuse_the_old_home() {
    let voters = topology(&["a", "b", "c"], None);
    let [a, b, c] = ["a", "b", "c"].map(|id| Link::new(replica(id, &voters)));
    let network = MemoryNetwork::new();
    let old_home = network.bind(identity("home"), address(1));
    let new_home = network.bind(identity("standby"), address(3));
    let transport = network.bind(identity("box"), address(2));
    let mut old = Coordinator::restore(
        identity("home"),
        address(1),
        Replicated::new(a.clone(), links(&[&b, &c])),
    )
    .unwrap();
    old.set_standbys(vec![HomePin {
        identity: identity("standby"),
        address: address(3),
    }]);
    let mut device = worker(&scratch("promoted").join("ledger.redb"));
    device.accept_offer(
        old.issue_offer("box", Role::Worker, Timestamp(1000))
            .unwrap(),
    );
    sync(&mut old, &old_home, &mut device, &transport)
        .await
        .unwrap();

    network.set_running(&identity("home").node_key, false);
    let mut unelected = Coordinator::restore(
        identity("standby"),
        address(3),
        Replicated::new(b.clone(), links(&[&a, &c])),
    )
    .unwrap();
    assert!(matches!(
        sync(&mut unelected, &new_home, &mut device, &transport).await,
        Err(SessionError::Refused(Refusal::StaleGeneration))
    ));
    drop(unelected);

    b.lock().campaign(&mut links(&[&c])).unwrap();
    let mut new = Coordinator::restore(
        identity("standby"),
        address(3),
        Replicated::new(b.clone(), links(&[&a, &c])),
    )
    .unwrap();
    network.set_running(&identity("home").node_key, false);
    sync(&mut new, &new_home, &mut device, &transport)
        .await
        .unwrap();

    network.set_running(&identity("home").node_key, true);
    network.set_running(&identity("standby").node_key, false);
    assert!(matches!(
        sync(&mut old, &old_home, &mut device, &transport).await,
        Err(SessionError::Refused(Refusal::StaleGeneration))
    ));
    old.assign(&transport.local_identity().node_key, attempt())
        .unwrap_err();
}

#[tokio::test]
async fn a_sleeping_standby_does_not_refuse_worker_heartbeats() {
    let voters = topology(&["a", "b"], None);
    let [a, b] = ["a", "b"].map(|id| Link::new(replica(id, &voters)));
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let transport = network.bind(identity("box"), address(2));
    let mut coordinator = Coordinator::restore(
        identity("home"),
        address(1),
        Replicated::new(a.clone(), links(&[&b])),
    )
    .unwrap();
    let mut device = worker(&scratch("asleep").join("ledger.redb"));
    device.accept_offer(
        coordinator
            .issue_offer("box", Role::Worker, Timestamp(1000))
            .unwrap(),
    );
    sync(&mut coordinator, &home, &mut device, &transport)
        .await
        .unwrap();
    b.sever();
    sync(&mut coordinator, &home, &mut device, &transport)
        .await
        .unwrap();
    coordinator
        .assign(&transport.local_identity().node_key, attempt())
        .unwrap_err();
}

#[test]
fn handoff_fences_duplicate_assignments_and_open_sessions() -> Result<(), Box<dyn std::error::Error>>
{
    use orbist_protocol::{
        Advertisement, Heartbeat, Message, PairingAccept, ProtocolVersion, Transcript,
    };

    let voters = topology(&["a", "b"], None);
    let [a, mut b] = ["a", "b"].map(|id| Link::new(replica(id, &voters)));
    let mut old = Coordinator::restore(
        identity("a"),
        address(1),
        Replicated::new(a.clone(), links(&[&b])),
    )?;
    let peer = identity("box");
    let key = DeviceKey::from_secret(&[7; 32]);
    let offer = old.issue_offer("box", Role::Worker, Timestamp(1000))?;
    let mut connect = || {
        let mut session = old.open(peer.clone())?;
        let Message::Challenge { nonce } = session.challenge() else {
            return Err::<_, Box<dyn std::error::Error>>("missing challenge".into());
        };
        let proof = key.prove(&Transcript {
            nonce: &nonce,
            identity: &peer,
            role: Role::Worker,
        })?;
        let accept = Message::PairingAccept(PairingAccept {
            offer_id: offer.offer_id,
            secret: offer.secret,
            role: Role::Worker,
            advertisement: Advertisement::new(
                ProtocolVersion::CURRENT,
                &["assignment", "heartbeat"],
            ),
            proof,
        });
        old.receive(&mut session, accept, Timestamp(1))?;
        Ok(session)
    };
    let mut first = connect()?;
    let mut second = connect()?;
    old.assign(&peer.node_key, attempt())?;
    let beat = Message::Heartbeat(Heartbeat {
        sequence: 1,
        free_slots: 1,
        running: Vec::new(),
    });
    assert!(matches!(
        old.receive(&mut first, beat.clone(), Timestamp(2))?,
        Message::AssignmentOffer { .. }
    ));
    a.lock().hand_off(&mut b)?;
    assert_eq!(
        old.assign(&peer.node_key, attempt()),
        Err(Refusal::StaleGeneration)
    );
    assert!(matches!(
        old.receive(&mut second, beat, Timestamp(3)),
        Err(Refusal::StaleGeneration)
    ));
    Ok(())
}
