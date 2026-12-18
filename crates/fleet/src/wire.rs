use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use orbist_net::{Connection, MAX_FRAME_BYTES, NetError, Transport};
use orbist_protocol::{Message, NodeKey};
use orbist_store::Change;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::{
    Link,
    consensus::{Append, AppendReply, FenceReceipt, VoteReply, VoteRequest},
};

const LARGEST_REQUEST: usize = 512 << 20;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Split {
    split: usize,
}

async fn send_whole(connection: &mut impl Connection, frame: Vec<u8>) -> Result<(), NetError> {
    if frame.len() <= MAX_FRAME_BYTES {
        return connection.send(frame).await;
    }
    let header = serde_json::to_vec(&Split { split: frame.len() }).map_err(io::Error::from)?;
    connection.send(header).await?;
    for part in frame.chunks(MAX_FRAME_BYTES) {
        connection.send(part.to_vec()).await?;
    }
    Ok(())
}

async fn receive_whole(connection: &mut impl Connection) -> Result<Vec<u8>, NetError> {
    let first = connection.receive().await?;
    let Ok(Split { split }) = serde_json::from_slice::<Split>(&first) else {
        return Ok(first);
    };
    if split > LARGEST_REQUEST {
        return Err(NetError::FrameTooLarge(split));
    }
    let mut frame = Vec::new();
    while frame.len() < split {
        let part = connection.receive().await?;
        if part.is_empty() {
            return Err(NetError::Closed);
        }
        frame.extend(part);
    }
    Ok(frame)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Request {
    Status,
    Append(Append<Vec<Change>>),
    Vote(VoteRequest),
    Watermark(crate::consensus::Watermark),
    Fence {
        generation: u64,
    },
    FenceStandby {
        generation: u64,
        successor: String,
        position: (u64, u64),
    },
    AcceptHandoff(FenceReceipt),
    Stage {
        moving: String,
        projects: Vec<String>,
    },
    Member(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Reply {
    Status { generation: u64 },
    Append(AppendReply),
    Vote(VoteReply),
    Witnessed,
    Fenced(Option<FenceReceipt>),
    Accepted(bool),
    Staged(Option<String>),
    Member(Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub from: String,
    pub leader: String,
    pub generation: u64,
}

pub trait Follower {
    fn id(&self) -> &str;

    fn call(&self, request: Request) -> Option<Reply>;
}

impl Follower for &dyn Follower {
    fn id(&self) -> &str {
        (**self).id()
    }
    fn call(&self, request: Request) -> Option<Reply> {
        (**self).call(request)
    }
}

const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
const ACCEPT_RETRY: Duration = Duration::from_millis(100);
const STAGE_DEADLINE: Duration = Duration::from_secs(120);
const FRAME_ALLOWANCE: Duration = Duration::from_secs(10);

type Admits = Arc<dyn Fn(&str) -> bool + Send + Sync>;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    replication: Request,
}

type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

#[derive(Clone)]
pub struct Relay {
    jobs: UnboundedSender<Job>,
}

impl Relay {
    pub fn start() -> io::Result<Self> {
        let (jobs, mut queued) = unbounded_channel::<Job>();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        thread::Builder::new()
            .name("replication".to_owned())
            .spawn(move || {
                runtime.block_on(async {
                    while let Some(job) = queued.recv().await {
                        tokio::spawn(job);
                    }
                });
            })?;
        Ok(Self { jobs })
    }

    pub fn serve<T>(
        &self,
        transport: Arc<T>,
        replica: Link,
        admits: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) where
        T: Transport + 'static,
        T::Connection: 'static,
    {
        self.spawn(serve_replica(transport, replica, admits));
    }

    fn spawn(&self, job: impl Future<Output = ()> + Send + 'static) {
        let _stopped = self.jobs.send(Box::pin(job)).is_err();
    }
}

pub async fn serve_replica<T>(
    transport: Arc<T>,
    replica: Link,
    admits: impl Fn(&str) -> bool + Send + Sync + 'static,
) where
    T: Transport,
    T::Connection: 'static,
{
    let tailnet = transport.local_identity().tailnet_id.clone();
    let admits: Admits = Arc::new(admits);
    loop {
        match transport.accept().await {
            Ok(connection) if connection.peer().tailnet_id == tailnet => {
                tokio::spawn(converse(connection, replica.clone(), Arc::clone(&admits)));
            }
            Ok(_) => {}
            Err(NetError::Closed) => return,
            Err(_) => tokio::time::sleep(ACCEPT_RETRY).await,
        }
    }
}

async fn converse(mut connection: impl Connection, replica: Link, admits: Admits) {
    if !admits(&connection.peer().device_name) {
        let leader = replica.lock().redirect().to_owned();
        let _closed = crate::session::send(&mut connection, Message::NotLeader { leader })
            .await
            .is_err();
        return;
    }
    let received = tokio::time::timeout(REQUEST_DEADLINE, receive_whole(&mut connection));
    let Ok(Ok(frame)) = received.await else {
        return;
    };
    if let Ok(envelope) = serde_json::from_slice::<Envelope>(&frame) {
        answer(&mut connection, replica, envelope.replication).await;
    }
}

async fn answer(connection: &mut impl Connection, replica: Link, request: Request) {
    orbist_trace::skip!("Authenticated peer dispatch, replica step records changes of authority");
    let from = connection.peer().device_name.clone();
    let answered = tokio::task::spawn_blocking(move || match request {
        Request::Vote(vote) if vote.candidate != from => None,
        Request::FenceStandby { ref successor, .. } if successor != &from => None,
        Request::Watermark(mark) if mark.leader != from => None,
        Request::Member(body) => Some(Reply::Member(replica.member(from, &body))),
        request => replica.lock().answer(request).ok(),
    })
    .await;
    if let Ok(Some(reply)) = answered
        && let Ok(frame) = serde_json::to_vec(&reply)
    {
        let _closed = connection.send(frame).await.is_err();
    }
}

pub async fn route<C: Connection>(
    mut connection: C,
    replica: &Link,
    admits: impl Fn(&str) -> bool,
) -> Result<Option<C>, NetError> {
    if !admits(&connection.peer().device_name) {
        return Ok(Some(connection));
    }
    let frame = receive_whole(&mut connection).await?;
    if let Ok(envelope) = serde_json::from_slice::<Envelope>(&frame) {
        answer(&mut connection, replica.clone(), envelope.replication).await;
    }
    Ok(None)
}

pub struct Remote<T> {
    witness: Option<crate::RemoteWitness>,
    id: String,
    relay: Relay,
    transport: Arc<T>,
    address: SocketAddr,
    deadline: Duration,
    pinned: Option<NodeKey>,
}

impl<T> Remote<T> {
    #[must_use]
    pub fn new(
        relay: Relay,
        transport: Arc<T>,
        name: impl Into<String>,
        address: SocketAddr,
        deadline: Duration,
    ) -> Self {
        orbist_trace::skip!("Constructs a peer descriptor before any network request");
        Self {
            id: name.into(),
            relay,
            transport,
            address,
            deadline,
            pinned: None,
            witness: None,
        }
    }

    #[must_use]
    pub fn voting_only(mut self, witness: crate::RemoteWitness) -> Self {
        orbist_trace::skip!("Bind a provider instead of dialing a replica socket");
        witness.id().clone_into(&mut self.id);
        self.witness = Some(witness);
        self
    }

    #[must_use]
    pub fn expecting(mut self, node: NodeKey) -> Self {
        self.pinned = Some(node);
        self
    }
}

async fn exchange<T: Transport>(
    transport: &T,
    name: &str,
    pinned: Option<&NodeKey>,
    address: SocketAddr,
    frame: Vec<u8>,
) -> Result<Vec<u8>, NetError> {
    let mut connection = transport.dial_unverified(address).await?;
    let peer = connection.peer();
    if peer.device_name != name
        || peer.tailnet_id != transport.local_identity().tailnet_id
        || pinned.is_some_and(|node| *node != peer.node_key)
    {
        return Err(NetError::Unreachable(address));
    }
    send_whole(&mut connection, frame).await?;
    connection.receive().await
}

impl<T> Follower for Remote<T>
where
    T: Transport + 'static,
    T::Connection: 'static,
{
    fn id(&self) -> &str {
        &self.id
    }

    fn call(&self, request: Request) -> Option<Reply> {
        orbist_trace::skip!(
            "Peer or signed vote transport, authority transitions trace at the replica"
        );
        if let Some(witness) = &self.witness {
            return witness.call(request);
        }
        let patience = match request {
            Request::Stage { .. } => self.deadline.max(STAGE_DEADLINE),
            _ => self.deadline,
        };
        let frame = serde_json::to_vec(&Envelope {
            replication: request,
        })
        .ok()?;
        let (answered, answer) = mpsc::channel();
        let transport = Arc::clone(&self.transport);
        let name = self.id.clone();
        let address = self.address;
        let parts = u32::try_from(frame.len() / MAX_FRAME_BYTES).unwrap_or(u32::MAX);
        let deadline = patience.saturating_add(FRAME_ALLOWANCE.saturating_mul(parts));
        let pinned = self.pinned.clone();
        self.relay.spawn(async move {
            let exchanged = exchange(transport.as_ref(), &name, pinned.as_ref(), address, frame);
            if let Ok(Ok(reply)) = tokio::time::timeout(deadline, exchanged).await {
                let _abandoned = answered.send(reply).is_err();
            }
        });
        let reply = answer.recv().ok()?;
        serde_json::from_slice(&reply).ok()
    }
}
