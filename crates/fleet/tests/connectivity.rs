#![allow(clippy::unwrap_used, clippy::panic)]

use std::net::SocketAddr;

use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_fleet::{Coordinator, Device, Liveness, SessionError, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport, NetError, Transport};
use orbist_protocol::{
    AttemptState, DeviceKey, NodeKey, PeerIdentity, ProtocolVersion, Refusal, Role, TailnetId,
    Timestamp, VIEW_FLOOR,
};

const HOME: u8 = 1;
const LATER: Timestamp = Timestamp(1_000_000);

fn identity(name: &str, tailnet: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId(tailnet.into()),
        device_name: name.into(),
    }
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([100, 64, 0, last], 4100))
}

struct Peer {
    device: Device,
    transport: MemoryTransport,
}

impl Peer {
    fn key(&self) -> NodeKey {
        self.transport.local_identity().node_key.clone()
    }
}

struct Rig {
    network: MemoryNetwork,
    home: MemoryTransport,
    coordinator: Coordinator,
}

impl Rig {
    fn new() -> Self {
        let network = MemoryNetwork::new();
        let home = network.bind(identity("home", "acme"), address(HOME));
        let coordinator = Coordinator::new(home.local_identity().clone(), address(HOME));
        Self {
            network,
            home,
            coordinator,
        }
    }

    fn peer(&self, name: &str, tailnet: &str, last: u8, role: Role) -> Peer {
        Peer {
            device: Device::new(DeviceKey::generate().unwrap(), role),
            transport: self.network.bind(identity(name, tailnet), address(last)),
        }
    }

    fn offer(&mut self, name: &str, role: Role, peer: &mut Peer) {
        let offer = self.coordinator.issue_offer(name, role, LATER).unwrap();
        peer.device.accept_offer(offer);
    }

    async fn sync(&mut self, peer: &mut Peer, now: u64) -> Result<(), SessionError> {
        exchange(
            &mut self.coordinator,
            &self.home,
            &mut peer.device,
            &peer.transport,
            Timestamp(now),
        )
        .await
    }

    async fn worker(&mut self, name: &str, last: u8) -> Peer {
        let mut peer = self.peer(name, "acme", last, Role::Worker);
        self.offer(name, Role::Worker, &mut peer);
        self.sync(&mut peer, 0).await.unwrap();
        peer
    }
}

fn refused(result: Result<(), SessionError>) -> Refusal {
    match result {
        Err(SessionError::Refused(refusal)) => refusal,
        other => panic!("expected refusal, got {other:?}"),
    }
}

fn attempt(task: &str, attempt: &str) -> AttemptRef {
    AttemptRef {
        task_id: TaskId(task.into()),
        attempt_id: AttemptId(attempt.into()),
    }
}

#[tokio::test]
async fn pairing_token_enrolls_a_headless_worker() {
    let mut rig = Rig::new();
    let mut peer = rig.peer("box", "acme", 2, Role::Worker);
    let token = rig
        .coordinator
        .issue_offer("box", Role::Worker, LATER)
        .unwrap()
        .to_token()
        .unwrap();
    peer.device.accept_offer(token.parse().unwrap());
    rig.sync(&mut peer, 5).await.unwrap();
    let status = rig.coordinator.status(&peer.key(), Timestamp(5)).unwrap();
    assert_eq!(status.liveness, Liveness::Online);
    assert_eq!(status.role, Role::Worker);
}

#[tokio::test]
async fn reused_credential_is_rejected() {
    let mut rig = Rig::new();
    let mut first = rig.peer("box", "acme", 2, Role::Worker);
    let offer = rig
        .coordinator
        .issue_offer("box", Role::Worker, LATER)
        .unwrap();
    first.device.accept_offer(offer.clone());
    rig.sync(&mut first, 0).await.unwrap();
    rig.coordinator.revoke(&first.key()).unwrap();

    let mut again = rig.peer("box", "acme", 2, Role::Worker);
    again.device.accept_offer(offer);
    assert_eq!(
        refused(rig.sync(&mut again, 1).await),
        Refusal::CredentialReused
    );
}

#[tokio::test]
async fn credential_is_scoped_to_device_and_role() {
    let mut rig = Rig::new();
    let mut wrong_device = rig.peer("thief", "acme", 2, Role::Worker);
    rig.offer("box", Role::Worker, &mut wrong_device);
    assert_eq!(
        refused(rig.sync(&mut wrong_device, 0).await),
        Refusal::OutOfScope
    );

    let mut wrong_role = rig.peer("box", "acme", 3, Role::Standby);
    rig.offer("box", Role::Worker, &mut wrong_role);
    assert_eq!(
        refused(rig.sync(&mut wrong_role, 0).await),
        Refusal::OutOfScope
    );
}

#[tokio::test]
async fn expired_credential_is_rejected() {
    let mut rig = Rig::new();
    let mut peer = rig.peer("box", "acme", 2, Role::Worker);
    rig.offer("box", Role::Worker, &mut peer);
    assert_eq!(
        refused(rig.sync(&mut peer, LATER.0).await),
        Refusal::CredentialExpired
    );
}

#[tokio::test(start_paused = true)]
async fn lost_welcome_can_be_retried_with_the_same_device() {
    let mut rig = Rig::new();
    let mut peer = rig.peer("box", "acme", 2, Role::Worker);
    rig.offer("box", Role::Worker, &mut peer);
    let home = rig.home.local_identity().node_key.clone();
    rig.network.drop_frames_after(&home, &peer.key(), 1, 1);
    assert!(matches!(
        rig.sync(&mut peer, 0).await,
        Err(SessionError::Net(NetError::TimedOut))
    ));
    rig.sync(&mut peer, LATER.0).await.unwrap();
}

#[tokio::test]
async fn retrying_a_used_offer_keeps_the_role_set_by_the_home() {
    let mut rig = Rig::new();
    let mut peer = rig.peer("box", "acme", 2, Role::Worker);
    let offer = rig
        .coordinator
        .issue_offer("box", Role::Worker, LATER)
        .unwrap();
    peer.device.accept_offer(offer.clone());
    rig.sync(&mut peer, 0).await.unwrap();
    rig.coordinator
        .set_role(&peer.key(), Role::Standby)
        .unwrap();

    peer.device.accept_offer(offer);
    rig.sync(&mut peer, 1).await.unwrap();
    assert_eq!(peer.device.role(), Role::Standby);
    let status = rig.coordinator.status(&peer.key(), Timestamp(1)).unwrap();
    assert_eq!(status.role, Role::Standby);
}

#[tokio::test]
async fn enrolled_node_cannot_enroll_twice() {
    let mut rig = Rig::new();
    let mut peer = rig.worker("box", 2).await;
    rig.offer("box", Role::Worker, &mut peer);
    assert_eq!(
        refused(rig.sync(&mut peer, 1).await),
        Refusal::DuplicateEnrollment
    );
}

#[tokio::test]
async fn device_on_another_tailnet_is_rejected() {
    let mut rig = Rig::new();
    let mut peer = rig.peer("box", "other", 2, Role::Worker);
    rig.offer("box", Role::Worker, &mut peer);
    assert_eq!(
        refused(rig.sync(&mut peer, 0).await),
        Refusal::ForeignTailnet
    );
}

#[tokio::test]
async fn enrolled_node_with_another_device_key_is_rejected() {
    let mut rig = Rig::new();
    let _original = rig.worker("box", 2).await;
    let mut clone = rig.peer("box", "acme", 2, Role::Worker);
    rig.offer("box", Role::Worker, &mut clone);
    assert_eq!(
        refused(rig.sync(&mut clone, 1).await),
        Refusal::DuplicateEnrollment
    );
    clone.device.forget_offer();
    assert_eq!(
        refused(rig.sync(&mut clone, 2).await),
        Refusal::InvalidProof
    );
}

#[tokio::test]
async fn home_address_answering_with_another_identity_is_rejected() {
    let mut rig = Rig::new();
    let mut peer = rig.worker("box", 2).await;
    let impostor = rig
        .network
        .bind(identity("impostor", "acme"), address(HOME));
    let result = exchange(
        &mut rig.coordinator,
        &impostor,
        &mut peer.device,
        &peer.transport,
        Timestamp(1),
    )
    .await;
    assert!(matches!(
        result,
        Err(SessionError::Net(NetError::IdentityMismatch { .. }))
    ));
}

#[tokio::test]
async fn revoked_device_cannot_reconnect_but_can_rejoin() {
    let mut rig = Rig::new();
    let mut peer = rig.worker("box", 2).await;
    rig.coordinator.revoke(&peer.key()).unwrap();
    assert_eq!(refused(rig.sync(&mut peer, 1).await), Refusal::Revoked);
    let status = rig.coordinator.status(&peer.key(), Timestamp(1)).unwrap();
    assert_eq!(status.liveness, Liveness::Revoked);
    assert_eq!(
        rig.coordinator.assign(&peer.key(), attempt("t", "a")),
        Err(Refusal::Revoked)
    );

    rig.offer("box", Role::Worker, &mut peer);
    rig.sync(&mut peer, 2).await.unwrap();
}

#[tokio::test]
async fn missed_heartbeats_keep_last_known_state() {
    let mut rig = Rig::new();
    let mut peer = rig.worker("box", 2).await;
    peer.device.set_free_slots(3);
    rig.sync(&mut peer, 10_000).await.unwrap();

    let online = rig
        .coordinator
        .status(&peer.key(), Timestamp(20_000))
        .unwrap();
    assert_eq!(online.liveness, Liveness::Online);
    let offline = rig
        .coordinator
        .status(&peer.key(), Timestamp(60_000))
        .unwrap();
    assert_eq!(offline.liveness, Liveness::Offline);
    assert_eq!(offline.last_seen, Timestamp(10_000));
    assert_eq!(offline.free_slots, 3);
}

#[tokio::test]
async fn partition_then_heal_reconciles_output_by_attempt_identity() {
    let mut rig = Rig::new();
    let mut peer = rig.worker("box", 2).await;
    let work = attempt("ORB-1", "1");
    rig.coordinator.assign(&peer.key(), work.clone()).unwrap();
    rig.sync(&mut peer, 1).await.unwrap();
    assert_eq!(
        rig.coordinator.assignment(&work).unwrap().state,
        AttemptState::Running
    );

    let home = rig.home.local_identity().node_key.clone();
    rig.network.partition(&home, &peer.key());
    peer.device.complete(&work, "done").unwrap();
    assert!(matches!(
        rig.sync(&mut peer, 2).await,
        Err(SessionError::Net(NetError::Unreachable(_)))
    ));
    assert_eq!(
        rig.coordinator.assignment(&work).unwrap().state,
        AttemptState::Running
    );

    rig.network.heal(&home, &peer.key());
    rig.sync(&mut peer, 3).await.unwrap();
    assert_eq!(
        rig.coordinator.assignment(&work).unwrap().state,
        AttemptState::Completed {
            output: "done".into()
        }
    );
}

#[tokio::test(start_paused = true)]
async fn lost_assignment_acknowledgement_does_not_start_a_second_execution() {
    let mut rig = Rig::new();
    let mut peer = rig.worker("box", 2).await;
    let work = attempt("ORB-1", "1");
    rig.coordinator.assign(&peer.key(), work.clone()).unwrap();
    let home = rig.home.local_identity().node_key.clone();

    rig.network.drop_frames_after(&peer.key(), &home, 3, 1);
    assert!(matches!(
        rig.sync(&mut peer, 1).await,
        Err(SessionError::Net(NetError::TimedOut))
    ));
    assert_eq!(peer.device.attempt(&work), Some(&AttemptState::Running));
    assert_eq!(peer.device.executions(), 1);

    rig.sync(&mut peer, 2).await.unwrap();
    assert_eq!(peer.device.executions(), 1);
    assert_eq!(
        rig.coordinator.assignment(&work).unwrap().state,
        AttemptState::Running
    );
}

#[tokio::test]
async fn one_attempt_identity_is_bound_to_one_device() {
    let mut rig = Rig::new();
    let first = rig.worker("a", 2).await;
    let second = rig.worker("b", 3).await;
    let work = attempt("ORB-1", "1");
    rig.coordinator.assign(&first.key(), work.clone()).unwrap();
    assert_eq!(
        rig.coordinator.assign(&second.key(), work),
        Err(Refusal::AttemptAlreadyAssigned)
    );
}

#[tokio::test]
async fn older_view_peer_joins_but_older_worker_is_refused() {
    let older = ProtocolVersion {
        major: VIEW_FLOOR,
        minor: 0,
    };
    let mut rig = Rig::new();
    let mut phone = rig.peer("phone", "acme", 2, Role::Phone);
    phone.device.set_version(older);
    rig.offer("phone", Role::Phone, &mut phone);
    rig.sync(&mut phone, 0).await.unwrap();
    assert_eq!(
        rig.coordinator.assign(&phone.key(), attempt("t", "a")),
        Err(Refusal::OutOfScope)
    );

    let mut worker = rig.peer("box", "acme", 3, Role::Worker);
    worker.device.set_version(older);
    rig.offer("box", Role::Worker, &mut worker);
    assert_eq!(
        refused(rig.sync(&mut worker, 0).await),
        Refusal::MajorOutOfWindow
    );
}

#[tokio::test]
async fn unpaired_device_is_not_enrolled() {
    let mut rig = Rig::new();
    let mut peer = rig.peer("box", "acme", 2, Role::Worker);
    assert!(matches!(
        rig.sync(&mut peer, 0).await,
        Err(SessionError::NotPaired)
    ));
}
