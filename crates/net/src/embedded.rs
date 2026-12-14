use std::{
    fmt::Display,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use orbist_protocol::PeerIdentity;
use tailscale::{AuthState, Config, Device, NodeInfo, netstack};

use crate::{NetError, TailnetNode, embedded_identity};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
const DIAL_TIMEOUT: Duration = Duration::from_secs(30);

pub struct EmbeddedConfig {
    pub key_file: PathBuf,
    pub auth_key: Option<String>,
    pub hostname: Option<String>,
    pub port: u16,
}

pub struct EmbeddedNode {
    device: Device,
    listener: netstack::TcpListener,
    identity: PeerIdentity,
    address: SocketAddr,
}

fn failed(error: impl Display) -> NetError {
    NetError::Embedded(error.to_string())
}

fn identify(node: &NodeInfo) -> Option<PeerIdentity> {
    embedded_identity(&node.stable_id.0, &node.hostname, node.tailnet.as_deref())
}

impl EmbeddedNode {
    pub async fn start(config: EmbeddedConfig) -> Result<Self, NetError> {
        tokio::time::timeout(STARTUP_TIMEOUT, Self::join(config))
            .await
            .map_err(|_| NetError::TimedOut)?
    }

    async fn join(config: EmbeddedConfig) -> Result<Self, NetError> {
        let mut settings = Config::default_with_key_file(&config.key_file)
            .await
            .map_err(failed)?;
        settings.requested_hostname = config.hostname;
        let device = Device::new(&settings, config.auth_key)
            .await
            .map_err(failed)?;
        if let AuthState::NotAuthorized(url) = device.is_authorized().await.map_err(failed)? {
            return Err(NetError::Unauthorized(url.to_string()));
        }
        let ip = IpAddr::V4(device.ipv4_addr().await.map_err(failed)?);
        let node = device.self_node().await.map_err(failed)?;
        let identity = identify(&node).ok_or_else(|| failed("this node has no tailnet name"))?;
        let address = SocketAddr::new(ip, config.port);
        let listener = device.tcp_listen(address).await.map_err(failed)?;
        Ok(Self {
            device,
            listener,
            identity,
            address,
        })
    }
}

impl TailnetNode for EmbeddedNode {
    type Stream = netstack::TcpStream;

    fn local_identity(&self) -> &PeerIdentity {
        &self.identity
    }

    fn local_address(&self) -> SocketAddr {
        self.address
    }

    async fn dial(&self, address: SocketAddr) -> Result<netstack::TcpStream, NetError> {
        tokio::time::timeout(DIAL_TIMEOUT, self.device.tcp_connect(address))
            .await
            .map_err(|_| NetError::Unreachable(address))?
            .map_err(|_| NetError::Unreachable(address))
    }

    async fn accept(&self) -> Result<(netstack::TcpStream, SocketAddr), NetError> {
        let stream = self.listener.accept().await.map_err(failed)?;
        let remote = stream.remote_addr();
        Ok((stream, remote))
    }

    async fn whois(&self, address: SocketAddr) -> Result<PeerIdentity, NetError> {
        self.device
            .peer_by_tailnet_ip(address.ip())
            .await
            .map_err(failed)?
            .as_ref()
            .and_then(identify)
            .ok_or(NetError::UnknownPeer(address))
    }
}
