use std::{
    collections::{HashMap, HashSet},
    future::Future,
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use orbist_protocol::{NodeKey, PeerIdentity};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::{Connection, MAX_FRAME_BYTES, NetError, Transport};

#[derive(Default)]
struct Link {
    partitioned: bool,
    delay: Duration,
    pass_before_drop: u32,
    to_drop: u32,
}

struct Listener {
    identity: PeerIdentity,
    inbox: UnboundedSender<MemoryConnection>,
}

#[derive(Default)]
struct State {
    listeners: HashMap<SocketAddr, Listener>,
    stopped: HashSet<NodeKey>,
    links: HashMap<(NodeKey, NodeKey), Link>,
}

impl State {
    fn reachable(&self, from: &NodeKey, to: &NodeKey) -> bool {
        !self.stopped.contains(from)
            && !self.stopped.contains(to)
            && !self
                .links
                .get(&(from.clone(), to.clone()))
                .is_some_and(|link| link.partitioned)
    }

    fn link(&mut self, from: &NodeKey, to: &NodeKey) -> &mut Link {
        self.links.entry((from.clone(), to.clone())).or_default()
    }
}

#[derive(Clone, Default)]
pub struct MemoryNetwork(Arc<Mutex<State>>);

impl MemoryNetwork {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn bind(&self, identity: PeerIdentity, address: SocketAddr) -> MemoryTransport {
        let (inbox, accepted) = unbounded_channel();
        self.state().listeners.insert(
            address,
            Listener {
                identity: identity.clone(),
                inbox,
            },
        );
        MemoryTransport {
            network: self.clone(),
            identity,
            address,
            accepted: tokio::sync::Mutex::new(accepted),
        }
    }

    pub fn partition(&self, first: &NodeKey, second: &NodeKey) {
        self.set_partitioned(first, second, true);
    }

    pub fn heal(&self, first: &NodeKey, second: &NodeKey) {
        self.set_partitioned(first, second, false);
    }

    fn set_partitioned(&self, first: &NodeKey, second: &NodeKey, partitioned: bool) {
        let mut state = self.state();
        state.link(first, second).partitioned = partitioned;
        state.link(second, first).partitioned = partitioned;
    }

    pub fn set_running(&self, node: &NodeKey, running: bool) {
        let mut state = self.state();
        if running {
            state.stopped.remove(node);
        } else {
            state.stopped.insert(node.clone());
        }
    }

    pub fn delay(&self, from: &NodeKey, to: &NodeKey, delay: Duration) {
        self.state().link(from, to).delay = delay;
    }

    pub fn drop_frames(&self, from: &NodeKey, to: &NodeKey, count: u32) {
        self.drop_frames_after(from, to, 0, count);
    }

    pub fn drop_frames_after(&self, from: &NodeKey, to: &NodeKey, pass: u32, count: u32) {
        let mut state = self.state();
        let link = state.link(from, to);
        link.pass_before_drop = pass;
        link.to_drop = count;
    }
}

pub struct MemoryTransport {
    network: MemoryNetwork,
    identity: PeerIdentity,
    address: SocketAddr,
    accepted: tokio::sync::Mutex<UnboundedReceiver<MemoryConnection>>,
}

impl Transport for MemoryTransport {
    type Connection = MemoryConnection;

    fn local_identity(&self) -> &PeerIdentity {
        &self.identity
    }

    fn local_address(&self) -> SocketAddr {
        self.address
    }

    fn dial_unverified(
        &self,
        address: SocketAddr,
    ) -> impl Future<Output = Result<MemoryConnection, NetError>> + Send {
        std::future::ready(self.open(address))
    }

    async fn accept(&self) -> Result<MemoryConnection, NetError> {
        self.accepted
            .lock()
            .await
            .recv()
            .await
            .ok_or(NetError::Closed)
    }
}

impl MemoryTransport {
    fn open(&self, address: SocketAddr) -> Result<MemoryConnection, NetError> {
        let state = self.network.state();
        let listener = state
            .listeners
            .get(&address)
            .filter(|listener| {
                state.reachable(&self.identity.node_key, &listener.identity.node_key)
            })
            .ok_or(NetError::Unreachable(address))?;
        let (to_listener, from_dialer) = unbounded_channel();
        let (to_dialer, from_listener) = unbounded_channel();
        let accepted = MemoryConnection {
            network: self.network.clone(),
            local: listener.identity.node_key.clone(),
            peer: self.identity.clone(),
            peer_address: self.address,
            outbound: to_dialer,
            inbound: from_dialer,
        };
        listener
            .inbox
            .send(accepted)
            .map_err(|_| NetError::Unreachable(address))?;
        Ok(MemoryConnection {
            network: self.network.clone(),
            local: self.identity.node_key.clone(),
            peer: listener.identity.clone(),
            peer_address: address,
            outbound: to_listener,
            inbound: from_listener,
        })
    }
}

pub struct MemoryConnection {
    network: MemoryNetwork,
    local: NodeKey,
    peer: PeerIdentity,
    peer_address: SocketAddr,
    outbound: UnboundedSender<Vec<u8>>,
    inbound: UnboundedReceiver<Vec<u8>>,
}

impl Connection for MemoryConnection {
    fn peer(&self) -> &PeerIdentity {
        &self.peer
    }

    async fn send(&mut self, frame: Vec<u8>) -> Result<(), NetError> {
        if frame.len() > MAX_FRAME_BYTES {
            return Err(NetError::FrameTooLarge(frame.len()));
        }
        let delay = {
            let mut state = self.network.state();
            if !state.reachable(&self.local, &self.peer.node_key) {
                return Err(NetError::Unreachable(self.peer_address));
            }
            let link = state.link(&self.local, &self.peer.node_key);
            if link.pass_before_drop > 0 {
                link.pass_before_drop -= 1;
            } else if link.to_drop > 0 {
                link.to_drop -= 1;
                return Ok(());
            }
            link.delay
        };
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        self.outbound.send(frame).map_err(|_| NetError::Closed)
    }

    async fn receive(&mut self) -> Result<Vec<u8>, NetError> {
        self.inbound.recv().await.ok_or(NetError::Closed)
    }
}
