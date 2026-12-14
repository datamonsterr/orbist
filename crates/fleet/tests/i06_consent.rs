#![allow(clippy::unwrap_used, clippy::panic)]

use std::net::SocketAddr;

use orbist_fleet::{
    CONSENT_GATE, Coordinator, Custodian, CustodyError, Device, Disclosure, Handle, SessionError,
    exchange,
};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp};
use secrecy::{ExposeSecret, SecretString};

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

#[tokio::test(start_paused = true)]
async fn bind_secret_custodian() {
    let mut rig = Rig::new();
    let worker = rig.worker("worker", 2).await;
    let mut pending = rig.peer("pending", "acme", 3, Role::Worker);
    rig.offer("pending", Role::Worker, &mut pending);
    let impostor = PeerIdentity {
        node_key: NodeKey("node-impostor".into()),
        ..identity("worker", "acme")
    };
    let mut custodian = Custodian::default();
    custodian.hold("forge-token", SecretString::from("canary".to_owned()));
    let handle = Handle {
        secret: "forge-token".into(),
        recipient: worker.key(),
        scope: "push alpha".into(),
        expires_at: Timestamp(10),
    };
    assert!(
        rig.coordinator
            .capabilities(&worker.key())
            .contains(CONSENT_GATE)
    );
    let confirmed = worker.transport.local_identity().clone();
    let mut redeem = |home: &Coordinator, peer: &PeerIdentity, scope: &str, now: u64| {
        custodian
            .redeem(home, peer, &handle, scope, Timestamp(now))
            .map(|secret| secret.expose_secret().to_owned())
    };

    let home = &mut rig.coordinator;
    assert_eq!(
        redeem(home, pending.transport.local_identity(), "push alpha", 0),
        Err(CustodyError::Enrollment)
    );
    assert_eq!(
        redeem(home, &impostor, "push alpha", 0),
        Err(CustodyError::Enrollment)
    );
    assert_eq!(
        redeem(home, &identity("worker", "other"), "push alpha", 0),
        Err(CustodyError::Tailnet)
    );
    assert_eq!(
        redeem(home, &confirmed, "push beta", 0),
        Err(CustodyError::Scope)
    );
    assert_eq!(
        redeem(home, &confirmed, "push alpha", 10),
        Err(CustodyError::Expired)
    );
    assert_eq!(
        redeem(home, &confirmed, "push alpha", 0),
        Ok("canary".to_owned())
    );
    home.withdraw_capability(&worker.key(), CONSENT_GATE)
        .unwrap();
    assert_eq!(
        redeem(home, &confirmed, "push alpha", 0),
        Err(CustodyError::Gate)
    );
    assert_eq!(
        custodian.history(),
        [Disclosure {
            node: worker.key(),
            secret: "forge-token".into(),
            scope: "push alpha".into(),
        }]
    );

    rig.coordinator.revoke(&worker.key()).unwrap();
    assert_eq!(
        custodian
            .redeem(
                &rig.coordinator,
                &confirmed,
                &handle,
                "push alpha",
                Timestamp(0)
            )
            .err(),
        Some(CustodyError::Enrollment)
    );
}
