use orbist_fleet::{Coordinator, Device, SessionError, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_policy::Operation;
use orbist_protocol::{DeviceKey, NodeKey, PeerIdentity, Role, TailnetId, Timestamp};
use std::{collections::BTreeMap, net::SocketAddr};
const HOME: u8 = 1;
const LATER: Timestamp = Timestamp(1_000_000);
pub(super) const ACTION: &str = "forge.push";

pub(super) fn identity(name: &str, tailnet: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId(tailnet.into()),
        device_name: name.into(),
    }
}

fn address(last: u8) -> SocketAddr {
    SocketAddr::from(([100, 64, 0, last], 4100))
}

pub(super) struct Peer {
    device: Device,
    pub(super) transport: MemoryTransport,
}

impl Peer {
    pub(super) fn key(&self) -> NodeKey {
        self.transport.local_identity().node_key.clone()
    }
}

pub(super) struct Rig {
    network: MemoryNetwork,
    home: MemoryTransport,
    pub(super) coordinator: Coordinator,
}

impl Rig {
    pub(super) fn new() -> Self {
        let network = MemoryNetwork::new();
        let home = network.bind(identity("home", "acme"), address(HOME));
        let coordinator = Coordinator::new(home.local_identity().clone(), address(HOME));
        Self {
            network,
            home,
            coordinator,
        }
    }

    pub(super) fn peer(&self, name: &str, tailnet: &str, last: u8, role: Role) -> Peer {
        Peer {
            device: Device::new(DeviceKey::generate().unwrap(), role),
            transport: self.network.bind(identity(name, tailnet), address(last)),
        }
    }

    pub(super) fn offer(&mut self, name: &str, role: Role, peer: &mut Peer) {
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

    pub(super) async fn worker(&mut self, name: &str, last: u8) -> Peer {
        let mut peer = self.peer(name, "acme", last, Role::Worker);
        self.offer(name, Role::Worker, &mut peer);
        self.sync(&mut peer, 0).await.unwrap();
        peer
    }
}

pub(super) fn push(pin: &NodeKey, policy_revision: u64) -> Operation {
    Operation {
        actor: "worker".to_owned(),
        project: "alpha".to_owned(),
        task: "push alpha".to_owned(),
        attempt: "1".to_owned(),
        step: "push".to_owned(),
        pin: pin.0.clone(),
        selection: "local".to_owned(),
        action: ACTION.to_owned(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".to_owned(),
        scope: "push".to_owned(),
        destination: "forge".to_owned(),
        policy_revision,
        config_revision: 1,
        secrets: BTreeMap::new(),
    }
}
