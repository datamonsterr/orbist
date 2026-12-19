#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::net::SocketAddr;

use common::{links, replica, scratch, topology};
use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_fleet::{Coordinator, Device, Link, Replicated, SessionError, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{
    AttemptState, DeviceKey, HomePin, NodeKey, PeerIdentity, Refusal, Role, TailnetId, Timestamp,
};
use orbist_remote::launch::{
    AdmitDecision::{Admitted, Answer},
    AdmitRefusal, FencedRefusal, Outcome,
    TargetAnswer::{Conflicting, Pending, Refused, Settled},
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

    let target = &transport.local_identity().node_key;
    let first = device.authenticated_generation();
    assert_eq!(
        device.admit_order(&attempt(), target, [1; 32]).unwrap(),
        Admitted
    );
    assert!(
        device
            .mark_started(&attempt(), [1; 32], "thread".into(), "run".into())
            .unwrap()
    );
    let blocked = another("blocked");
    let refusal = device.admit_order(&blocked, target, [2; 32]).unwrap();
    assert!(matches!(
        refusal,
        Answer(Settled(Outcome::NotStarted {
            refused: Some(FencedRefusal::Full),
            ..
        }))
    ));

    network.set_running(&identity("home").node_key, false);
    let mut unelected = Coordinator::restore(
        identity("standby"),
        address(3),
        Replicated::new(b.clone(), links(&[&a, &c])),
    )
    .unwrap();
    assert!(matches!(
        sync(&mut unelected, &new_home, &mut device, &transport).await,
        Err(SessionError::Refused {
            reason: Refusal::StaleGeneration,
            ..
        })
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

    assert!(device.authenticated_generation() > first);
    assert_eq!(
        device.admit_order(&attempt(), target, [1; 32]).unwrap(),
        Answer(Settled(Outcome::Started {
            thread_id: "thread".into(),
            run_id: "run".into(),
        }))
    );
    device.set_free_slots(4);
    assert_eq!(
        device.admit_order(&blocked, target, [2; 32]).unwrap(),
        refusal
    );
    assert_eq!(device.executions(), 1);

    network.set_running(&identity("home").node_key, true);
    network.set_running(&identity("standby").node_key, false);
    assert!(matches!(
        sync(&mut old, &old_home, &mut device, &transport).await,
        Err(SessionError::Refused {
            reason: Refusal::StaleGeneration,
            ..
        })
    ));
    assert_eq!(device.authenticated_generation(), None);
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
        health: None,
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

fn another(id: &str) -> AttemptRef {
    AttemptRef {
        attempt_id: AttemptId(id.into()),
        ..attempt()
    }
}

#[tokio::test]
async fn pending_orders_survive_restart_and_only_real_starts_consume_live_slots()
-> Result<(), Box<dyn std::error::Error>> {
    let ledger = scratch("orders").join("ledger.redb");
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let transport = network.bind(identity("box"), address(2));
    let mut coordinator = Coordinator::new(identity("home"), address(1));
    let offer = coordinator.issue_offer("box", Role::Worker, Timestamp(1000))?;
    let target = &transport.local_identity().node_key;
    let order = attempt();
    let mut device = worker(&ledger);
    device.accept_offer(offer.clone());
    assert!(matches!(
        device.admit_order(&order, target, [1; 32]),
        Err(SessionError::Refused {
            reason: Refusal::Unauthenticated,
            ..
        })
    ));
    sync(&mut coordinator, &home, &mut device, &transport).await?;
    assert_eq!(
        device.admit_order(&order, &identity("other").node_key, [1; 32])?,
        Answer(Refused(AdmitRefusal::WrongWorker))
    );
    assert_eq!(device.admit_order(&order, target, [1; 32])?, Admitted);
    assert_eq!(device.attempt(&order), Some(&AttemptState::Pending));
    assert_eq!(device.executions(), 0);
    device.set_draining(true)?;
    drop(device);

    let mut device = worker(&ledger);
    assert_eq!(device.authenticated_generation(), None);
    device.accept_offer(offer.clone());
    sync(&mut coordinator, &home, &mut device, &transport).await?;
    assert_eq!(
        device.admit_order(&order, target, [1; 32])?,
        Answer(Pending)
    );
    assert_eq!(
        device.admit_order(&order, target, [2; 32])?,
        Answer(Conflicting)
    );
    let drained = another("drained");
    let refusal = device.admit_order(&drained, target, [1; 32])?;
    assert!(matches!(
        refusal,
        Answer(Settled(Outcome::NotStarted {
            refused: Some(FencedRefusal::Cordoned),
            ..
        }))
    ));
    device.set_draining(false)?;
    let full = another("full");
    let blocked = device.admit_order(&full, target, [1; 32])?;
    assert!(matches!(
        blocked,
        Answer(Settled(Outcome::NotStarted {
            refused: Some(FencedRefusal::Full),
            ..
        }))
    ));
    let done = AttemptState::Completed {
        output: "done".into(),
    };
    assert!(!device.finish_order(&order, [1; 32], done.clone())?);
    assert!(!device.mark_started(&order, [2; 32], "thread".into(), "run".into())?);
    assert!(device.mark_started(&order, [1; 32], "thread".into(), "run".into())?);
    assert!(!device.mark_started(&order, [1; 32], "thread".into(), "run".into())?);
    assert!(!device.finish_order(&order, [2; 32], done.clone())?);
    assert_eq!(device.executions(), 1);
    drop(device);

    let mut device = worker(&ledger);
    device.accept_offer(offer);
    sync(&mut coordinator, &home, &mut device, &transport).await?;
    assert_eq!(device.attempt(&order), Some(&AttemptState::Running));
    assert!(device.finish_order(&order, [1; 32], done.clone())?);
    assert_eq!(device.attempt(&order), Some(&done));
    assert_eq!(device.admit_order(&drained, target, [1; 32])?, refusal);
    assert_eq!(device.admit_order(&full, target, [1; 32])?, blocked);
    assert!(!device.mark_started(&full, [1; 32], "thread".into(), "run".into())?);
    let declined = another("declined");
    assert_eq!(device.admit_order(&declined, target, [1; 32])?, Admitted);
    assert!(device.finish_order(
        &declined,
        [1; 32],
        AttemptState::Failed {
            reason: "no provider".into()
        }
    )?);
    assert_eq!(
        device.admit_order(&declined, target, [1; 32])?,
        Answer(Settled(Outcome::NotStarted {
            reason: "no provider".into(),
            refused: None
        }))
    );
    assert_eq!(device.executions(), 0);
    Ok(())
}

#[tokio::test]
async fn a_legacy_ledger_is_never_reinterpreted_as_an_approved_launch()
-> Result<(), Box<dyn std::error::Error>> {
    use orbist_store::{Change, Record, Scope};
    use serde_json::json;

    let path = scratch("legacy").join("ledger.redb");
    let ledger = Store::open(&path)?;
    let record = |key: String, value| {
        Change::Put(Record {
            scope: Scope::Ledger,
            key,
            value,
            updated_at: 0,
        })
    };
    ledger.apply(&[
        record(
            "homes".into(),
            json!({"Homes":{"generation":0,"standbys":[]}}),
        ),
        record(
            serde_json::to_string(&attempt())?,
            json!({"Attempt":{"attempt":attempt(),"state":{"status":"running"}}}),
        ),
    ])?;
    drop(ledger);
    let mut device = worker(&path);
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let transport = network.bind(identity("box"), address(2));
    let target = &transport.local_identity().node_key;
    let mut coordinator = Coordinator::new(identity("home"), address(1));
    device.accept_offer(coordinator.issue_offer("box", Role::Worker, Timestamp(1000))?);
    sync(&mut coordinator, &home, &mut device, &transport).await?;
    coordinator.assign(target, attempt())?;
    sync(&mut coordinator, &home, &mut device, &transport).await?;
    assert_eq!(device.attempt(&attempt()), Some(&AttemptState::Running));
    assert_eq!(
        device.admit_order(&attempt(), target, [1; 32])?,
        Answer(Conflicting)
    );
    assert_eq!(device.executions(), 0);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn lost_refusal_ack_never_starts_legacy_work_when_capacity_returns()
-> Result<(), Box<dyn std::error::Error>> {
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let transport = network.bind(identity("box"), address(2));
    let target = &transport.local_identity().node_key;
    let mut coordinator = Coordinator::new(identity("home"), address(1));
    let mut device = worker(&scratch("refusal").join("ledger.redb"));
    device.accept_offer(coordinator.issue_offer("box", Role::Worker, Timestamp(1000))?);
    sync(&mut coordinator, &home, &mut device, &transport).await?;
    device.set_free_slots(0);
    coordinator.assign(target, attempt())?;
    network.drop_frames_after(target, &home.local_identity().node_key, 3, 1);
    assert!(matches!(
        sync(&mut coordinator, &home, &mut device, &transport).await,
        Err(SessionError::Net(orbist_net::NetError::TimedOut))
    ));
    device.set_free_slots(1);
    sync(&mut coordinator, &home, &mut device, &transport).await?;
    assert!(
        matches!(device.attempt(&attempt()), Some(AttemptState::Failed { reason }) if reason == "placement_full")
    );
    assert!(matches!(
        coordinator.assignment(&attempt()).map(|a| &a.state),
        Some(AttemptState::Failed { .. })
    ));
    assert_eq!(device.executions(), 0);
    Ok(())
}

#[tokio::test]
async fn withdrawal_keeps_the_slot_until_the_provider_confirms_termination()
-> Result<(), Box<dyn std::error::Error>> {
    let network = MemoryNetwork::new();
    let home = network.bind(identity("home"), address(1));
    let transport = network.bind(identity("box"), address(2));
    let target = &transport.local_identity().node_key;
    let mut coordinator = Coordinator::new(identity("home"), address(1));
    let mut device = worker(&scratch("withdraw-order").join("ledger.redb"));
    device.accept_offer(coordinator.issue_offer("box", Role::Worker, Timestamp(1000))?);
    sync(&mut coordinator, &home, &mut device, &transport).await?;
    coordinator.assign(target, attempt())?;
    assert_eq!(device.admit_order(&attempt(), target, [1; 32])?, Admitted);
    assert!(device.mark_started(&attempt(), [1; 32], "thread".into(), "run".into())?);
    coordinator.supersede(&attempt(), target, another("next"), &[])?;
    sync(&mut coordinator, &home, &mut device, &transport).await?;
    assert!(device.withdrawal_requested(&attempt()));
    assert!(!device.withdrawal_requested(&another("next")));
    assert_eq!(device.attempt(&attempt()), Some(&AttemptState::Running));
    assert!(
        matches!(device.attempt(&another("next")), Some(AttemptState::Failed {reason}) if reason=="placement_full")
    );
    assert!(device.finish_order(
        &attempt(),
        [1; 32],
        AttemptState::Failed {
            reason: "terminated".into()
        }
    )?);
    assert_eq!(
        device.admit_order(&another("third"), target, [1; 32])?,
        Admitted
    );
    Ok(())
}

#[test]
fn independent_placers_race_for_the_last_durable_slot() {
    let ledger = scratch("race").join("ledger.redb");
    let place = |order: &AttemptRef| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let store = loop {
            match Store::open(&ledger) {
                Err(orbist_store::StoreError::Locked) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                result => break result.unwrap(),
            }
        };
        let mut device =
            Device::persistent(DeviceKey::from_secret(&[7; 32]), Role::Worker, store).unwrap();
        let network = MemoryNetwork::new();
        let home = network.bind(identity("home"), address(1));
        let transport = network.bind(identity("box"), address(2));
        let mut coordinator = Coordinator::new(identity("home"), address(1));
        device.accept_offer(
            coordinator
                .issue_offer("box", Role::Worker, Timestamp(1000))
                .unwrap(),
        );
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(sync(&mut coordinator, &home, &mut device, &transport))
            .unwrap();
        device
            .admit_order(order, &identity("box").node_key, [1; 32])
            .unwrap()
    };
    let start = std::sync::Barrier::new(2);
    let race = |order| {
        start.wait();
        let decision = place(&order);
        (order, decision)
    };
    let mut results = std::thread::scope(|scope| {
        let first = scope.spawn(|| race(another("one")));
        let second = scope.spawn(|| race(another("two")));
        [first.join().unwrap(), second.join().unwrap()]
    });
    results.sort_by_key(|(_, decision)| *decision != Admitted);
    let [(winner, admitted), (loser, refusal)] = results;
    assert_eq!(admitted, Admitted);
    assert!(matches!(
        refusal,
        Answer(Settled(Outcome::NotStarted {
            refused: Some(FencedRefusal::Full),
            ..
        }))
    ));
    assert_eq!(place(&winner), Answer(Pending));
    assert_eq!(place(&loser), refusal);
}
