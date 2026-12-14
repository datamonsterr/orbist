use std::{
    io,
    pin::Pin,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use orbist_net::{Connection, NetError, Transport};
use orbist_protocol::PeerIdentity;
use orbist_store::Change;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::{
    Link,
    consensus::{Append, AppendReply, FenceReceipt, VoteReply, VoteRequest},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Request {
    Status,
    Append(Append<Vec<Change>>),
    Vote(VoteRequest),
    Fence { generation: u64 },
    AcceptHandoff(FenceReceipt),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Reply {
    Status { generation: u64 },
    Append(AppendReply),
    Vote(VoteReply),
    Fenced(Option<FenceReceipt>),
    Accepted(bool),
}

pub trait Follower {
    fn id(&self) -> &str;

    fn call(&self, request: Request) -> Option<Reply>;
}

const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

type Admits = Arc<dyn Fn(&str) -> bool + Send + Sync>;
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
        self.spawn(serve_replica(transport, replica, Arc::new(admits)));
    }

    fn spawn(&self, job: impl Future<Output = ()> + Send + 'static) {
        let _stopped = self.jobs.send(Box::pin(job)).is_err();
    }
}

async fn serve_replica<T>(transport: Arc<T>, replica: Link, admits: Admits)
where
    T: Transport,
    T::Connection: 'static,
{
    let tailnet = transport.local_identity().tailnet_id.clone();
    loop {
        match transport.accept().await {
            Ok(connection) if connection.peer().tailnet_id == tailnet => {
                tokio::spawn(answer(connection, replica.clone(), Arc::clone(&admits)));
            }
            Ok(_) => {}
            Err(NetError::Closed) => return,
            Err(_) => tokio::time::sleep(ACCEPT_RETRY).await,
        }
    }
}

async fn answer(mut connection: impl Connection, replica: Link, admits: Admits) {
    if !admits(&connection.peer().device_name) {
        return;
    }
    let Ok(Ok(frame)) = tokio::time::timeout(REQUEST_DEADLINE, connection.receive()).await else {
        return;
    };
    let Ok(request) = serde_json::from_slice::<Request>(&frame) else {
        return;
    };
    let answered = tokio::task::spawn_blocking(move || replica.lock().answer(request).ok()).await;
    if let Ok(Some(reply)) = answered
        && let Ok(frame) = serde_json::to_vec(&reply)
    {
        let _closed = connection.send(frame).await.is_err();
    }
}

pub struct Remote<T> {
    id: String,
    relay: Relay,
    transport: Arc<T>,
    peer: PeerIdentity,
    address: std::net::SocketAddr,
    deadline: Duration,
}

impl<T> Remote<T> {
    #[must_use]
    pub fn new(
        relay: Relay,
        transport: Arc<T>,
        peer: PeerIdentity,
        address: std::net::SocketAddr,
        deadline: Duration,
    ) -> Self {
        Self {
            id: peer.device_name.clone(),
            relay,
            transport,
            peer,
            address,
            deadline,
        }
    }
}

async fn exchange<T: Transport>(
    transport: &T,
    peer: &PeerIdentity,
    address: std::net::SocketAddr,
    frame: Vec<u8>,
) -> Result<Vec<u8>, NetError> {
    let mut connection = transport.connect(address, peer).await?;
    connection.send(frame).await?;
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
        let frame = serde_json::to_vec(&request).ok()?;
        let (answered, answer) = mpsc::channel();
        let transport = Arc::clone(&self.transport);
        let peer = self.peer.clone();
        let (address, deadline) = (self.address, self.deadline);
        self.relay.spawn(async move {
            let exchanged = exchange(transport.as_ref(), &peer, address, frame);
            if let Ok(Ok(reply)) = tokio::time::timeout(deadline, exchanged).await {
                let _abandoned = answered.send(reply).is_err();
            }
        });
        let reply = answer.recv().ok()?;
        serde_json::from_slice(&reply).ok()
    }
}
