use std::{
    env,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use orbist_fleet::{Coordinator, CoordinatorError, Device, ReplicaError, SessionError, serve};
use orbist_net::{
    Connection, EmbeddedConfig, EmbeddedNode, LocalApi, NetError, SystemNode, TailnetNode,
    TailscaleTransport, Transport,
};
use orbist_protocol::{NodeKey, PairingOffer, PeerIdentity, ProtocolError, TailnetId, Timestamp};
use orbist_store::{Store, StoreError};

use crate::{
    args::{Cli, Command, NodeArgs, NodeKind, Offer},
    loopback::LoopbackNode,
    state::{self, StateError},
};

const DEFAULT_PORT: u16 = 4100;
const OFFER_LIFETIME: Duration = Duration::from_secs(600);
const SESSION_TIMEOUT: Duration = Duration::from_secs(30);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub(crate) enum RunError {
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Coordinator(#[from] CoordinatorError),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error(transparent)]
    Durability(#[from] ReplicaError),
}

enum Task {
    Coordinate(Vec<Offer>),
    Work {
        offer: Box<PairingOffer>,
        once: bool,
    },
}

pub(crate) async fn run(cli: Cli) -> Result<(), RunError> {
    let (node, task) = match cli.command {
        Command::Coordinator { node, offers } => (node, Task::Coordinate(offers)),
        Command::Worker { node, join, once } => {
            let offer = Box::new(join.parse()?);
            (node, Task::Work { offer, once })
        }
    };
    let (role, default_port) = match task {
        Task::Coordinate(_) => ("coordinator", DEFAULT_PORT),
        Task::Work { .. } => ("worker", 0),
    };
    let directory = state::directory(node.state.clone(), role)?;
    let port = node.port.unwrap_or(default_port);
    match node.kind {
        NodeKind::System => {
            let system = SystemNode::bind(LocalApi::system(), port).await?;
            perform(TailscaleTransport::new(system), &directory, task).await
        }
        NodeKind::Embedded => {
            let embedded = EmbeddedNode::start(EmbeddedConfig {
                key_file: directory.join("tailscale.json"),
                auth_key: env::var("TS_AUTH_KEY").ok(),
                hostname: node.name,
                port: if port == 0 { DEFAULT_PORT } else { port },
            })
            .await?;
            perform(TailscaleTransport::new(embedded), &directory, task).await
        }
        NodeKind::Loopback => {
            let loopback = LoopbackNode::bind(loopback_identity(&node), port).await?;
            perform(TailscaleTransport::new(loopback), &directory, task).await
        }
    }
}

fn loopback_identity(node: &NodeArgs) -> PeerIdentity {
    let name = node.name.clone().unwrap_or_else(|| "loopback".to_owned());
    PeerIdentity {
        node_key: NodeKey(format!("loopback-{name}")),
        tailnet_id: TailnetId(node.tailnet.clone().unwrap_or_default()),
        device_name: name,
    }
}

async fn perform<N: TailnetNode>(
    transport: TailscaleTransport<N>,
    directory: &Path,
    task: Task,
) -> Result<(), RunError> {
    match task {
        Task::Coordinate(offers) => coordinate(&transport, directory, offers).await,
        Task::Work { offer, once } => work(&transport, directory, *offer, once).await,
    }
}

async fn coordinate<T: Transport>(
    transport: &T,
    directory: &Path,
    offers: Vec<Offer>,
) -> Result<(), RunError> {
    let store = Store::open(&directory.join("orbist.redb"))?;
    let mut coordinator = Coordinator::restore(
        transport.local_identity().clone(),
        transport.local_address(),
        store,
    )?;
    for offer in offers {
        let lifetime = u64::try_from(OFFER_LIFETIME.as_millis()).unwrap_or(u64::MAX);
        let expires_at = Timestamp(now().0.saturating_add(lifetime));
        let token = coordinator
            .issue_offer(&offer.name, offer.role, expires_at)?
            .to_token()?;
        println!("offer {} {token}", offer.name);
    }
    println!("listening {}", transport.local_address());
    loop {
        let mut connection = match transport.accept().await {
            Ok(connection) => connection,
            Err(error) => {
                eprintln!("{error}");
                continue;
            }
        };
        let name = connection.peer().device_name.clone();
        let session = serve(&mut coordinator, &mut connection, now());
        match tokio::time::timeout(SESSION_TIMEOUT, session).await {
            Ok(Ok(()) | Err(SessionError::Net(NetError::Closed))) => {
                println!("session {name}: ok");
            }
            Ok(Err(error)) => println!("session {name}: {error}"),
            Err(_) => println!("session {name}: {}", NetError::TimedOut),
        }
    }
}

async fn work<T: Transport>(
    transport: &T,
    directory: &Path,
    offer: PairingOffer,
    once: bool,
) -> Result<(), RunError> {
    let ledger = Store::open(&directory.join("ledger.redb"))?;
    let mut device = Device::persistent(state::device_key(directory)?, offer.role, ledger)?;
    device.accept_offer(offer);
    let mut enrolled = false;
    loop {
        match device.sync(transport).await {
            Ok(()) => {
                if !enrolled {
                    println!("enrolled");
                    enrolled = true;
                }
                if once {
                    return Ok(());
                }
            }
            Err(error @ SessionError::Refused(_)) => return Err(error.into()),
            Err(error) if once => return Err(error.into()),
            Err(error) => eprintln!("{error}"),
        }
        tokio::time::sleep(HEARTBEAT_INTERVAL).await;
    }
}

fn now() -> Timestamp {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Timestamp(u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX))
}
