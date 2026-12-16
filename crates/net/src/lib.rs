mod address;
mod embedded;
mod keyed;
mod local_api;
mod memory;
mod race;
mod relay;
mod tailscale;
mod tunnel;

use std::{future::Future, io, net::SocketAddr};

pub use address::{AddressBook, PathKind};
pub use embedded::{EmbeddedConfig, EmbeddedNode};
pub use keyed::{DeviceKey, Direct, KeyedTransport, Roster, Route, Stream};
pub use local_api::{LocalApi, LocalApiError, LocalStatus, system_socket};
pub use memory::{MemoryConnection, MemoryNetwork, MemoryTransport};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
pub use race::{
    ActiveRoute, DialGate, DialSlot, LiveConnection, RaceConfig, RouteRacer, RouteTarget,
};
pub use relay::{RelayEndpoint, RelayListener, RelayRoute, RelayServer, RelayTap};
pub use tailscale::{FramedConnection, SystemNode, TailnetNode, TailscaleTransport};
pub use tunnel::SshTunnel;

pub const MAX_FRAME_BYTES: usize = 1 << 20;

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("{0} is unreachable")]
    Unreachable(SocketAddr),
    #[error("expected node {expected:?}, found {found:?}")]
    IdentityMismatch {
        expected: Box<PeerIdentity>,
        found: Box<PeerIdentity>,
    },
    #[error("expected tailnet {expected:?}, found {found:?}")]
    ForeignTailnet {
        expected: TailnetId,
        found: TailnetId,
    },
    #[error("connection closed")]
    Closed,
    #[error("SSH tunnel failed: {0}")]
    Ssh(String),
    #[error("device key is unusable: {0}")]
    DeviceKey(String),
    #[error("peer did not answer in time")]
    TimedOut,
    #[error("frame of {0} bytes exceeds the limit")]
    FrameTooLarge(usize),
    #[error("cannot listen on {address}: {source}")]
    Bind {
        address: SocketAddr,
        source: io::Error,
    },
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    LocalApi(#[from] LocalApiError),
    #[error("authorize this device at {0}")]
    Unauthorized(String),
    #[error("{0} is not a known node in this tailnet")]
    UnknownPeer(SocketAddr),
    #[error(
        "{}at {address} presented a key that is not pinned{}; pin it with --pin NAME=FINGERPRINT (the device prints it with `orbist --headless remote-key --state DIR`)",
        name.as_deref().map_or_default(|name| format!("{name} ")),
        key.as_deref().map_or_default(|key| format!(" (starts {key})"))
    )]
    Unpinned {
        address: SocketAddr,
        key: Option<String>,
        name: Option<String>,
    },
    #[error("built-in Tailscale failed: {0}")]
    Embedded(String),
    #[error("the {0:?} path is not allowed")]
    PathNotAllowed(PathKind),
    #[error("relay failed: {0}")]
    Relay(String),
    #[error("relay is disabled and no direct path is reachable")]
    RelayDisabled,
    #[error(transparent)]
    Entropy(#[from] orbist_protocol::ProtocolError),
}

#[must_use]
pub fn embedded_identity(
    stable_id: &str,
    hostname: &str,
    tailnet: Option<&str>,
) -> Option<PeerIdentity> {
    let tailnet = tailnet.filter(|tailnet| !tailnet.is_empty())?;
    Some(PeerIdentity {
        node_key: NodeKey(stable_id.to_owned()),
        tailnet_id: TailnetId(tailnet.to_owned()),
        device_name: hostname.to_owned(),
    })
}

pub fn verify_pinned(found: &PeerIdentity, pinned: &PeerIdentity) -> Result<(), NetError> {
    if found.tailnet_id != pinned.tailnet_id {
        Err(NetError::ForeignTailnet {
            expected: pinned.tailnet_id.clone(),
            found: found.tailnet_id.clone(),
        })
    } else if found.node_key != pinned.node_key {
        Err(NetError::IdentityMismatch {
            expected: Box::new(pinned.clone()),
            found: Box::new(found.clone()),
        })
    } else {
        Ok(())
    }
}

pub trait Connection: Send {
    fn peer(&self) -> &PeerIdentity;

    fn send(&mut self, frame: Vec<u8>) -> impl Future<Output = Result<(), NetError>> + Send;

    fn receive(&mut self) -> impl Future<Output = Result<Vec<u8>, NetError>> + Send;
}

pub trait Transport: Send + Sync {
    type Connection: Connection;

    fn local_identity(&self) -> &PeerIdentity;

    fn local_address(&self) -> SocketAddr;

    fn dial_unverified(
        &self,
        address: SocketAddr,
    ) -> impl Future<Output = Result<Self::Connection, NetError>> + Send;

    fn accept(&self) -> impl Future<Output = Result<Self::Connection, NetError>> + Send;

    fn connect(
        &self,
        address: SocketAddr,
        pinned: &PeerIdentity,
    ) -> impl Future<Output = Result<Self::Connection, NetError>> + Send {
        async move {
            let connection = self.dial_unverified(address).await?;
            verify_pinned(connection.peer(), pinned)?;
            Ok(connection)
        }
    }
}
