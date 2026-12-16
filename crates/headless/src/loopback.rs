use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use orbist_net::{NetError, TailnetNode};
use orbist_protocol::PeerIdentity;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const GREETING_LIMIT: usize = 4096;
const GREETING_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct LoopbackNode {
    identity: PeerIdentity,
    listener: TcpListener,
    address: SocketAddr,
    peers: Mutex<HashMap<SocketAddr, PeerIdentity>>,
}

impl LoopbackNode {
    pub(crate) async fn bind(identity: PeerIdentity, port: u16) -> Result<Self, NetError> {
        orbist_trace::skip!("The caller records node.bind_failed with the address and error kind");
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = TcpListener::bind(address)
            .await
            .map_err(|source| NetError::Bind { address, source })?;
        let address = listener.local_addr()?;
        Ok(Self {
            identity,
            listener,
            address,
            peers: Mutex::new(HashMap::new()),
        })
    }

    async fn greet(&self, stream: &mut TcpStream, peer: SocketAddr) -> Result<(), NetError> {
        let identity = tokio::time::timeout(GREETING_TIMEOUT, self.exchange(stream))
            .await
            .map_err(|_| NetError::TimedOut)??;
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(peer, identity);
        Ok(())
    }

    async fn exchange(&self, stream: &mut TcpStream) -> Result<PeerIdentity, NetError> {
        let own = serde_json::to_vec(&self.identity).map_err(std::io::Error::from)?;
        stream
            .write_u32(u32::try_from(own.len()).unwrap_or(u32::MAX))
            .await?;
        stream.write_all(&own).await?;
        let length = usize::try_from(stream.read_u32().await?).unwrap_or(usize::MAX);
        if length > GREETING_LIMIT {
            return Err(NetError::FrameTooLarge(length));
        }
        let mut theirs = vec![0; length];
        stream.read_exact(&mut theirs).await?;
        Ok(serde_json::from_slice(&theirs).map_err(std::io::Error::from)?)
    }
}

impl TailnetNode for LoopbackNode {
    type Stream = TcpStream;

    fn local_identity(&self) -> &PeerIdentity {
        &self.identity
    }

    fn local_address(&self) -> SocketAddr {
        self.address
    }

    async fn dial(&self, address: SocketAddr) -> Result<TcpStream, NetError> {
        if !address.ip().is_loopback() {
            return Err(NetError::Unreachable(address));
        }
        let mut stream = TcpStream::connect(address)
            .await
            .map_err(|_| NetError::Unreachable(address))?;
        self.greet(&mut stream, address).await?;
        Ok(stream)
    }

    async fn accept(&self) -> Result<(TcpStream, SocketAddr), NetError> {
        let (mut stream, address) = self.listener.accept().await?;
        self.greet(&mut stream, address).await?;
        Ok((stream, address))
    }

    fn whois(
        &self,
        address: SocketAddr,
    ) -> impl Future<Output = Result<PeerIdentity, NetError>> + Send {
        let peer = self
            .peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&address)
            .cloned()
            .ok_or(NetError::UnknownPeer(address));
        std::future::ready(peer)
    }
}
