use std::{future::Future, io, net::SocketAddr};

use orbist_protocol::PeerIdentity;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use crate::{Connection, LocalApi, MAX_FRAME_BYTES, NetError, Transport};

pub trait TailnetNode: Send + Sync {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;

    fn local_identity(&self) -> &PeerIdentity;

    fn local_address(&self) -> SocketAddr;

    fn dial(
        &self,
        address: SocketAddr,
    ) -> impl Future<Output = Result<Self::Stream, NetError>> + Send;

    fn accept(&self) -> impl Future<Output = Result<(Self::Stream, SocketAddr), NetError>> + Send;

    fn whois(
        &self,
        address: SocketAddr,
    ) -> impl Future<Output = Result<PeerIdentity, NetError>> + Send;
}

pub struct SystemNode {
    api: LocalApi,
    listener: TcpListener,
    identity: PeerIdentity,
    address: SocketAddr,
}

impl SystemNode {
    pub async fn bind(api: LocalApi, port: u16) -> Result<Self, NetError> {
        orbist_trace::skip!("The caller records node.bind_failed with the address and error kind");
        let status = api.status().await?;
        let address = SocketAddr::new(status.address, port);
        let listener = TcpListener::bind(address)
            .await
            .map_err(|source| NetError::Bind { address, source })?;
        let address = listener.local_addr()?;
        Ok(Self {
            api,
            listener,
            identity: status.identity,
            address,
        })
    }
}

impl TailnetNode for SystemNode {
    type Stream = TcpStream;

    fn local_identity(&self) -> &PeerIdentity {
        &self.identity
    }

    fn local_address(&self) -> SocketAddr {
        self.address
    }

    async fn dial(&self, address: SocketAddr) -> Result<TcpStream, NetError> {
        TcpStream::connect(address)
            .await
            .map_err(|_| NetError::Unreachable(address))
    }

    async fn accept(&self) -> Result<(TcpStream, SocketAddr), NetError> {
        Ok(self.listener.accept().await?)
    }

    async fn whois(&self, address: SocketAddr) -> Result<PeerIdentity, NetError> {
        Ok(self.api.whois(address).await?)
    }
}

pub struct TailscaleTransport<N> {
    node: N,
}

impl<N: TailnetNode> TailscaleTransport<N> {
    #[must_use]
    pub fn new(node: N) -> Self {
        Self { node }
    }

    pub fn node(&self) -> &N {
        &self.node
    }
}

impl<N: TailnetNode> Transport for TailscaleTransport<N> {
    type Connection = FramedConnection<N::Stream>;

    fn local_identity(&self) -> &PeerIdentity {
        self.node.local_identity()
    }

    fn local_address(&self) -> SocketAddr {
        self.node.local_address()
    }

    async fn dial_unverified(&self, address: SocketAddr) -> Result<Self::Connection, NetError> {
        let stream = self.node.dial(address).await?;
        let peer = self.node.whois(address).await?;
        Ok(FramedConnection { peer, stream })
    }

    async fn accept(&self) -> Result<Self::Connection, NetError> {
        let (stream, address) = self.node.accept().await?;
        let peer = self.node.whois(address).await?;
        Ok(FramedConnection { peer, stream })
    }
}

pub struct FramedConnection<S> {
    peer: PeerIdentity,
    stream: S,
}

impl<S> FramedConnection<S> {
    pub(crate) fn new(peer: PeerIdentity, stream: S) -> Self {
        Self { peer, stream }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Connection for FramedConnection<S> {
    fn peer(&self) -> &PeerIdentity {
        &self.peer
    }

    async fn send(&mut self, frame: Vec<u8>) -> Result<(), NetError> {
        let length = u32::try_from(frame.len())
            .ok()
            .filter(|_| frame.len() <= MAX_FRAME_BYTES)
            .ok_or(NetError::FrameTooLarge(frame.len()))?;
        self.stream.write_u32(length).await?;
        self.stream.write_all(&frame).await?;
        Ok(self.stream.flush().await?)
    }

    async fn receive(&mut self) -> Result<Vec<u8>, NetError> {
        let length = self.stream.read_u32().await.map_err(closed)?;
        let length = usize::try_from(length).unwrap_or(usize::MAX);
        if length > MAX_FRAME_BYTES {
            return Err(NetError::FrameTooLarge(length));
        }
        let mut frame = vec![0; length];
        self.stream.read_exact(&mut frame).await.map_err(closed)?;
        Ok(frame)
    }
}

fn closed(error: io::Error) -> NetError {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        NetError::Closed
    } else {
        NetError::Io(error)
    }
}
