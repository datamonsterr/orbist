use std::{collections::BTreeMap, net::SocketAddr, time::Duration};

use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_fleet::{Coordinator, CoordinatorError, Device, Liveness, SessionError, exchange};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{
    AttemptState, DeviceKey, NodeKey, PairingOffer, PeerIdentity, Progress, ProtocolError,
    ProtocolVersion, Refusal, Role, TailnetId, Timestamp,
};

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const OFFER_LIFETIME: Duration = Duration::from_secs(600);
const PORT: u16 = 4100;

#[derive(Debug, thiserror::Error)]
pub enum SimError {
    #[error("no device named {0}")]
    UnknownDevice(String),
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Coordinator(#[from] CoordinatorError),
    #[error(transparent)]
    Journey(#[from] journey::Unsupported),
}

#[must_use]
pub fn attempt(task: &str, attempt: &str) -> AttemptRef {
    AttemptRef {
        task_id: TaskId(task.to_owned()),
        attempt_id: AttemptId(attempt.to_owned()),
    }
}

struct Node {
    transport: MemoryTransport,
    device: Option<Device>,
}

pub struct Sim {
    network: MemoryNetwork,
    coordinator: Coordinator,
    home: String,
    nodes: BTreeMap<String, Node>,
    now: u64,
    world: world::World,
    external_home: bool,
}

fn identity(name: &str, tailnet: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(format!("node-{name}")),
        tailnet_id: TailnetId(tailnet.to_owned()),
        device_name: name.to_owned(),
    }
}

fn address(host: usize) -> SocketAddr {
    let [.., high, low] = host.to_be_bytes();
    SocketAddr::from(([100, 64, high, low], PORT))
}

fn coordinator(home: &PeerIdentity, world: &world::World) -> Coordinator {
    world
        .home_journal()
        .and_then(|journal| Coordinator::restore(home.clone(), address(1), journal).ok())
        .unwrap_or_else(|| Coordinator::new(home.clone(), address(1)))
}

fn replica_coordinator(
    transport: &MemoryTransport,
    world: &world::World,
) -> Result<Coordinator, journey::Unsupported> {
    let identity = transport.local_identity();
    let name = &identity.device_name;
    let journal = orbist_fleet::Replicated::new(world.replica(name)?, world.peers(name));
    Coordinator::restore(identity.clone(), transport.local_address(), journal)
        .map_err(|_| world::FAILED)
}

impl orbist_engine::execution::Authority for Sim {
    fn identity(&self) -> &PeerIdentity {
        self.coordinator.identity()
    }

    fn now(&self) -> Timestamp {
        Timestamp(self.now)
    }

    fn confirms(&self, peer: &PeerIdentity) -> Result<(), Refusal> {
        let name = &peer.device_name;
        if self.peer(name).ok() != Some(peer)
            || !self.world.connected(&self.home, name)
            || !self.world.running(&self.home)
            || !self.world.running(name)
        {
            return Err(Refusal::OutOfScope);
        }
        self.coordinator.confirms(peer)
    }
}

impl Sim {
    #[must_use]
    pub fn new(home: &str, tailnet: &str) -> Self {
        let network = MemoryNetwork::new();
        let transport = network.bind(identity(home, tailnet), address(1));
        let world = world::World::new(home, network.clone());
        let coordinator = coordinator(transport.local_identity(), &world);
        let node = Node {
            transport,
            device: None,
        };
        Self {
            network,
            coordinator,
            home: home.to_owned(),
            nodes: BTreeMap::from([(home.to_owned(), node)]),
            now: 0,
            world,
            external_home: false,
        }
    }

    pub fn add(&mut self, name: &str, role: Role, tailnet: &str) -> Result<(), SimError> {
        let transport = self
            .network
            .bind(identity(name, tailnet), address(self.nodes.len() + 1));
        let device = Some(Device::new(DeviceKey::generate()?, role));
        self.nodes
            .insert(name.to_owned(), Node { transport, device });
        Ok(())
    }

    pub fn offer(&mut self, name: &str, role: Role) -> Result<PairingOffer, SimError> {
        self.offer_to(name, role, None)
    }

    pub fn offer_to(
        &mut self,
        name: &str,
        role: Role,
        pin: Option<NodeKey>,
    ) -> Result<PairingOffer, SimError> {
        let lifetime = u64::try_from(OFFER_LIFETIME.as_millis()).unwrap_or(u64::MAX);
        let expires_at = Timestamp(self.now.saturating_add(lifetime));
        Ok(self
            .coordinator
            .issue_offer_to(name, role, expires_at, pin)?)
    }

    pub async fn enroll(&mut self, name: &str, offer: &PairingOffer) -> Result<(), SimError> {
        self.device_mut(name)?.accept_offer(offer.clone());
        self.sync(name).await
    }

    pub async fn pair(&mut self, name: &str) -> Result<(), SimError> {
        let role = self.device_mut(name)?.role();
        let offer = self.offer(name, role)?;
        self.enroll(name, &offer).await?;
        if self.world.enlist(name, role)? {
            let home = identity(&self.home, "team");
            let home = self
                .nodes
                .get(&self.home)
                .map_or(home, |node| node.transport.local_identity().clone());
            self.coordinator = coordinator(&home, &self.world);
        }
        Ok(())
    }

    async fn sync_device(&mut self, name: &str, device: &mut Device) -> Result<(), SimError> {
        let now = Timestamp(self.now);
        let mut servers = Vec::new();
        let mut standbys = Vec::new();
        for (id, node) in &self.nodes {
            if self.role(id) != Some(Role::Standby) || self.world.replica(id).is_err() {
                continue;
            }
            let transport = &node.transport;
            standbys.push(orbist_protocol::HomePin {
                identity: transport.local_identity().clone(),
                address: transport.local_address(),
            });
            let world = &self.world;
            servers.push(Box::pin(async move {
                while let Ok(mut connection) = transport.accept().await {
                    let Ok(mut home) = replica_coordinator(transport, world) else {
                        continue;
                    };
                    let _ended = orbist_fleet::serve(&mut home, &mut connection, now).await;
                }
            }));
        }
        let home = &self.nodes.get(&self.home).ok_or(world::FAILED)?.transport;
        let transport = &self.nodes.get(name).ok_or(world::FAILED)?.transport;
        let mut former;
        let coordinator = if self.world.deposed(&self.home) {
            former = replica_coordinator(home, &self.world)?;
            &mut former
        } else {
            &mut self.coordinator
        };
        coordinator.set_standbys(standbys);
        let mut client = std::pin::pin!(exchange(coordinator, home, device, transport, now));
        std::future::poll_fn(|cx| {
            for server in &mut servers {
                let _ended = server.as_mut().poll(cx);
            }
            client.as_mut().poll(cx)
        })
        .await?;
        Ok(())
    }

    pub async fn sync(&mut self, name: &str) -> Result<(), SimError> {
        if self.world.replica(name).is_ok() || self.world.deposed(&self.home) {
            self.world.replicate();
        }
        if self.world.deposed(&self.home) && self.role(name) != Some(Role::Worker) {
            return Ok(());
        }
        let mut device = self
            .nodes
            .get_mut(name)
            .and_then(|node| node.device.take())
            .ok_or_else(|| SimError::UnknownDevice(name.to_owned()))?;
        let result = self.sync_device(name, &mut device).await;
        if let Some(node) = self.nodes.get_mut(name) {
            node.device = Some(device);
        }
        if result.is_ok() {
            self.apply_settings(name)?;
            self.report_interrupted_update(name);
            self.deliver_receipts(name)?;
            self.drain()?;
        }
        result
    }

    pub async fn advance(&mut self, duration: Duration) {
        let step = u64::try_from(HEARTBEAT_INTERVAL.as_millis()).unwrap_or(u64::MAX);
        let end = self
            .now
            .saturating_add(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX));
        let names: Vec<String> = self.nodes.keys().cloned().collect();
        let _unsupervised = self.supervise();
        while self.now < end {
            self.now = end.min(self.now.saturating_add(step));
            for name in &names {
                let _unreachable = self.sync(name).await;
            }
            self.world.tick(HEARTBEAT_INTERVAL);
            if let Ok(mut journal) = self.world.journal(&self.world.home) {
                let _unavailable =
                    orbist_engine::execution::resume_pools(&mut journal, self.now / 1000);
            }
        }
    }

    pub fn partition(&mut self, first: &str, second: &str) {
        self.world.set_connected(first, second, false);
        if let (Some(first), Some(second)) = (self.key(first), self.key(second)) {
            self.network.partition(&first, &second);
        }
    }

    pub fn heal(&mut self, first: &str, second: &str) {
        self.world.set_connected(first, second, true);
        if let (Some(first), Some(second)) = (self.key(first), self.key(second)) {
            self.network.heal(&first, &second);
        }
    }

    pub fn kill(&mut self, name: &str) {
        if name == self.home && self.expects_supervisor() {
            self.world.supervised = true;
        }
        self.world.set_running(name, false);
        if let Some(key) = self.key(name) {
            self.network.set_running(&key, false);
        }
    }

    pub fn restart(&mut self, name: &str) {
        self.boot(name);
        let _unrecovered = self.recover_update(name).is_err();
    }

    fn boot(&mut self, name: &str) {
        self.world.set_running(name, true);
        self.world.service.recover(name);
        if let Some(node) = self.nodes.get_mut(name) {
            let identity = node.transport.local_identity().clone();
            self.network.set_running(&identity.node_key, true);
            node.transport = self
                .network
                .bind(identity.clone(), node.transport.local_address());
            if name == self.home && !self.external_home {
                self.coordinator = coordinator(&identity, &self.world);
            }
        }
    }

    fn follow_leader(&mut self, device: &str) {
        let leads = self.world.deposed(&self.home)
            && self
                .world
                .writers(device)
                .iter()
                .any(|writer| writer == device);
        if let Some(node) = self.nodes.get(device).filter(|_| leads) {
            self.coordinator = coordinator(node.transport.local_identity(), &self.world);
        }
    }

    pub fn sleep_laptop(&mut self, name: &str) {
        self.kill(name);
    }

    pub fn wake(&mut self, name: &str) {
        self.restart(name);
    }

    pub fn impersonate(&mut self, impostor: &str, victim: &str) {
        let Some(address) = self
            .nodes
            .get(victim)
            .map(|node| node.transport.local_address())
        else {
            return;
        };
        if let Some(node) = self.nodes.get_mut(impostor) {
            let identity = node.transport.local_identity().clone();
            node.transport = self.network.bind(identity, address);
        }
    }

    pub fn peer(&self, name: &str) -> Result<&PeerIdentity, SimError> {
        self.nodes
            .get(name)
            .map(|node| node.transport.local_identity())
            .ok_or_else(|| SimError::UnknownDevice(name.into()))
    }

    pub fn coordinator(&mut self) -> &mut Coordinator {
        &mut self.coordinator
    }

    pub fn capabilities(&self, name: &str) -> Result<std::collections::BTreeSet<String>, SimError> {
        Ok(self.coordinator.capabilities(&self.known_key(name)?))
    }

    pub fn assign(&mut self, name: &str, attempt: &AttemptRef) -> Result<(), SimError> {
        let key = self.known_key(name)?;
        Ok(self.coordinator.assign(&key, attempt.clone())?)
    }

    pub fn complete(
        &mut self,
        name: &str,
        attempt: &AttemptRef,
        output: &str,
    ) -> Result<(), SimError> {
        self.device_mut(name)?
            .complete(attempt, output)
            .ok_or(SimError::Refused(Refusal::NotEnrolled))
    }

    pub fn set_version(&mut self, name: &str, version: ProtocolVersion) -> Result<(), SimError> {
        self.device_mut(name)?.set_version(version);
        Ok(())
    }

    pub fn change_role(&mut self, name: &str, role: Role) -> Result<(), SimError> {
        let key = self.known_key(name)?;
        Ok(self.coordinator.set_role(&key, role)?)
    }

    pub fn remove(&mut self, name: &str) -> Result<(), SimError> {
        let key = self.known_key(name)?;
        Ok(self.coordinator.revoke(&key)?)
    }

    pub fn record_progress(
        &mut self,
        attempt: &AttemptRef,
        progress: Progress,
    ) -> Result<(), SimError> {
        Ok(self.coordinator.set_progress(attempt, progress)?)
    }

    pub fn watch(&mut self, name: &str, attempt: &AttemptRef) -> Result<(), SimError> {
        self.device_mut(name)?.watch(attempt.clone());
        Ok(())
    }

    #[must_use]
    pub fn progress(&self, name: &str) -> Option<Progress> {
        self.device(name).and_then(Device::progress).cloned()
    }

    #[must_use]
    pub fn role(&self, name: &str) -> Option<Role> {
        self.device(name).map(Device::role)
    }

    #[must_use]
    pub fn liveness(&self, name: &str) -> Option<Liveness> {
        self.coordinator
            .status(&self.key(name)?, Timestamp(self.now))
            .map(|status| status.liveness)
    }

    #[must_use]
    pub fn state(&self, attempt: &AttemptRef) -> Option<AttemptState> {
        self.coordinator
            .assignment(attempt)
            .map(|assignment| assignment.state.clone())
    }

    #[must_use]
    pub fn executions(&self, name: &str) -> u32 {
        let adapted = self
            .world
            .adapter_launches
            .iter()
            .filter(|binding| binding.machine == name)
            .fold(0, |count, _| count + 1);
        self.device(name).map_or(0, Device::executions) + adapted
    }

    fn device(&self, name: &str) -> Option<&Device> {
        self.nodes.get(name).and_then(|node| node.device.as_ref())
    }

    fn known_key(&self, name: &str) -> Result<NodeKey, SimError> {
        self.key(name)
            .ok_or_else(|| SimError::UnknownDevice(name.to_owned()))
    }

    fn key(&self, name: &str) -> Option<NodeKey> {
        self.nodes
            .get(name)
            .map(|node| node.transport.local_identity().node_key.clone())
    }

    fn device_mut(&mut self, name: &str) -> Result<&mut Device, SimError> {
        self.nodes
            .get_mut(name)
            .and_then(|node| node.device.as_mut())
            .ok_or_else(|| SimError::UnknownDevice(name.to_owned()))
    }
}

pub mod journey;
mod persisted;
mod world;
