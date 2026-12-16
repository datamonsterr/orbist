mod keyed;
mod token;

use std::{
    env, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use orbist_engine::execution::{self, Platform, Programs, ToolServer, service_unit};
use orbist_fleet::{
    Coordinator, CoordinatorError, Device, Durable, Link, Relay, Remote, Replica, ReplicaError,
    Replicated, SessionError, Tick, Topology, Watchdog, route, serve, serve_replica,
};
use orbist_net::{
    Connection, EmbeddedConfig, EmbeddedNode, LocalApi, NetError, SystemNode, TailnetNode,
    TailscaleTransport, Transport,
};
use orbist_protocol::{
    DeviceControl, HomePin, LocalReply, LocalRequest, NodeKey, PairingOffer, PeerIdentity,
    ProtocolError, TailnetId, Timestamp,
};
use orbist_store::{Store, StoreError};

use crate::{
    args::{Cli, Command, NodeArgs, NodeKind, Offer, Peer, ServicePlatform},
    local,
    loopback::LoopbackNode,
    mcp,
    phone::{self, Gate, Hosted, Posting, Whois},
    remote,
    service::Service,
    staged::{Batch, Staged},
    state::{self, StateError},
    update::{self, Fleet, Restart, Updater, Workers},
};

const DEFAULT_PORT: u16 = 4100;
const ROLLOUT_DEADLINE: Duration = Duration::from_secs(120);
const OFFER_LIFETIME: Duration = Duration::from_secs(600);
const SESSION_TIMEOUT: Duration = Duration::from_secs(30);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const REPLICATION_DEADLINE: Duration = Duration::from_secs(5);
const ELECTION_POLL: Duration = Duration::from_millis(200);
const PIN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error, strum_macros::IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub(crate) enum RunError {
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("cannot listen on {address}: {source}{}", advice(.source.kind(), .option))]
    Listen {
        address: SocketAddr,
        option: &'static str,
        source: io::Error,
    },
    #[error(transparent)]
    Coordinator(#[from] CoordinatorError),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error(transparent)]
    Durability(#[from] ReplicaError),
    #[error(transparent)]
    Replication(#[from] io::Error),
    #[error(transparent)]
    Update(#[from] update::CheckError),
}

fn advice(kind: io::ErrorKind, option: &str) -> String {
    orbist_trace::skip!("Pure text for the bind failure the caller already reports");
    match kind {
        io::ErrorKind::AddrInUse => format!(
            ". Another Orbist coordinator may already be running on it. Stop it, or choose a different address with {option}"
        ),
        io::ErrorKind::AddrNotAvailable => format!(
            ". This device has no such address. Check that the network is up, or choose another with {option}"
        ),
        io::ErrorKind::PermissionDenied => {
            format!(". This user may not listen on it. Choose a port above 1023 with {option}")
        }
        _ => String::new(),
    }
}

pub(crate) fn listening(error: NetError, option: &'static str) -> RunError {
    match error {
        NetError::Bind { address, source } => {
            orbist_trace::event!("node.bind_failed", "option": option, "kind": format!("{:?}", source.kind()));
            RunError::Listen {
                address,
                option,
                source,
            }
        }
        other => other.into(),
    }
}

enum Task {
    Coordinate {
        offers: Vec<Offer>,
        standbys: Vec<Peer>,
        witness: Option<Peer>,
    },
    Follow {
        home: Peer,
        peers: Vec<Peer>,
    },
    Work {
        offer: Box<PairingOffer>,
        once: bool,
    },
}

fn print_unit(platform: ServicePlatform, arguments: &[String]) -> Result<(), RunError> {
    let platform = match platform {
        ServicePlatform::Linux => Platform::Linux,
        ServicePlatform::Macos => Platform::MacOs,
        ServicePlatform::Windows => Platform::Windows,
    };
    let program = std::env::current_exe()?.display().to_string();
    let unit = service_unit(platform, &program, arguments);
    eprintln!("save as {} then run: {}", unit.file, unit.enable);
    print!("{}", unit.contents);
    Ok(())
}

pub(crate) async fn run(
    cli: Cli,
    service_prefix: &[&str],
    restart: Restart,
    open_cloud: crate::OpenCloud,
) -> Result<(), RunError> {
    orbist_trace::skip!("lib.rs records headless.started, finished and failed for the command");
    let (node, task) = match cli.command {
        Command::ServiceUnit {
            platform,
            arguments,
        } => {
            let command: Vec<String> = service_prefix
                .iter()
                .map(ToString::to_string)
                .chain(arguments)
                .collect();
            return print_unit(platform, &command);
        }
        Command::Mcp { state, agent } => {
            let directory = state::directory(state, "coordinator")?;
            return Ok(mcp::serve(directory, agent).await?);
        }
        Command::Coordinator {
            node,
            offers,
            standbys,
            witness,
        } => (
            node,
            Task::Coordinate {
                offers,
                standbys,
                witness,
            },
        ),
        command @ (Command::RequestDesktop { .. }
        | Command::AllowDesktop { .. }
        | Command::ForgetDesktop { .. }
        | Command::RemoteKey { .. }
        | Command::RemoteJoin { .. }
        | Command::RemoteLeave { .. }
        | Command::Remote { .. }) => return desktop(command).await,
        Command::Standby(follower) | Command::Witness(follower) => {
            let (home, peers) = (follower.home, follower.peers);
            (follower.node, Task::Follow { home, peers })
        }
        Command::Worker {
            node,
            join,
            join_file,
            once,
        } => {
            let token = token::resolve(join, join_file.as_deref(), node.name.as_deref())?;
            let offer = Box::new(token.parse()?);
            (node, Task::Work { offer, once })
        }
    };
    start_node(node, task, service_prefix, restart, open_cloud).await
}

async fn start_node(
    node: NodeArgs,
    mut task: Task,
    service_prefix: &[&str],
    restart: Restart,
    open_cloud: crate::OpenCloud,
) -> Result<(), RunError> {
    let (role, default_port) = match task {
        Task::Coordinate { .. } => ("coordinator", DEFAULT_PORT),
        Task::Follow { .. } => ("replica", DEFAULT_PORT),
        Task::Work { .. } => ("worker", 0),
    };
    orbist_trace::event!("node.start", "role": role, "transport": node.kind.as_ref(),
        "updates": node.update.manifest.is_some(), "phone": node.phone_listen.is_some(),
        "remote": node.remote_listen.is_some());
    let directory = state::directory(node.state.clone(), role)?;
    if role == "coordinator" {
        eprintln!(
            "Starting the coordinator; state directory {}",
            directory.display()
        );
    }
    let updater = update::configure(node.update.clone(), &directory, restart)?;
    let programs = node
        .confine_programs
        .as_ref()
        .map_or_else(Programs::installed, |root| {
            Programs::confined(root.as_os_str(), root)
        });
    let agents = Agents {
        open_cloud,
        programs,
        actions: actions(service_prefix, &directory)?,
        updater,
        phone: node.phone_listen,
        remote: node.remote_listen,
        whois: Some(Arc::new(|_| Box::pin(async { None }))),
        relay: node
            .phone_relay
            .as_deref()
            .map(|base| Arc::new(Hosted::new(base)) as Posting),
        worker_flags: token::flags(&node),
    };
    let port = node.port.unwrap_or(default_port);
    if matches!(node.kind, NodeKind::Lan | NodeKind::Ssh) {
        if node.tailnet.is_some() {
            return Err(io::Error::other("LAN and SSH do not use --tailnet").into());
        }
    } else if node.bind.is_some() || !node.pins.is_empty() || node.ssh.server.is_some() {
        return Err(io::Error::other("--bind, --pin and --ssh require --node lan or ssh").into());
    }
    match node.kind {
        NodeKind::Lan | NodeKind::Ssh => {
            let transport = keyed::bind(node, port, &directory, &mut task).await?;
            perform(Arc::new(transport), &directory, agents, task).await
        }
        NodeKind::System => {
            let system = SystemNode::bind(LocalApi::system(), port)
                .await
                .map_err(|error| listening(error, "--port"))?;
            tailnet(TailscaleTransport::new(system), &directory, agents, task).await
        }
        NodeKind::Embedded => {
            let embedded = EmbeddedNode::start(EmbeddedConfig {
                key_file: directory.join("tailscale.json"),
                auth_key: env::var("TS_AUTH_KEY").ok(),
                hostname: node.name,
                port: if port == 0 { DEFAULT_PORT } else { port },
            })
            .await?;
            tailnet(TailscaleTransport::new(embedded), &directory, agents, task).await
        }
        NodeKind::Loopback => {
            let loopback = LoopbackNode::bind(loopback_identity(&node), port)
                .await
                .map_err(|error| listening(error, "--port"))?;
            tailnet(TailscaleTransport::new(loopback), &directory, agents, task).await
        }
    }
}

pub(crate) fn actions(service_prefix: &[&str], directory: &Path) -> Result<ToolServer, RunError> {
    let mut arguments: Vec<String> = service_prefix.iter().map(ToString::to_string).collect();
    arguments.extend([
        "mcp".to_owned(),
        "--state".to_owned(),
        std::path::absolute(directory)?.display().to_string(),
    ]);
    Ok(ToolServer {
        program: std::env::current_exe()?.display().to_string(),
        arguments,
    })
}

fn loopback_identity(node: &NodeArgs) -> PeerIdentity {
    let name = node.name.clone().unwrap_or_else(|| "loopback".to_owned());
    PeerIdentity {
        node_key: NodeKey(format!("loopback-{name}")),
        tailnet_id: TailnetId(node.tailnet.clone().unwrap_or_default()),
        device_name: name,
    }
}

async fn tailnet<N>(
    transport: TailscaleTransport<N>,
    directory: &Path,
    agents: Agents,
    task: Task,
) -> Result<(), RunError>
where
    N: TailnetNode + 'static,
    <TailscaleTransport<N> as Transport>::Connection: 'static,
{
    let transport = Arc::new(transport);
    let agents = Agents {
        whois: Some(whois(Arc::clone(&transport))),
        ..agents
    };
    perform(transport, directory, agents, task).await
}

async fn perform<T: Transport + 'static>(
    transport: Arc<T>,
    directory: &Path,
    agents: Agents,
    task: Task,
) -> Result<(), RunError>
where
    T::Connection: 'static,
{
    match task {
        Task::Coordinate {
            offers,
            standbys,
            witness,
        } => {
            if standbys.is_empty() && witness.is_none() {
                if let Some(updater) = agents.updater.clone() {
                    updater.schedule();
                }
                let store = Store::open(&directory.join("orbist.redb"))?;
                let (coordinator, batch) = restore(transport.as_ref(), store)?;
                let home = Home {
                    coordinator,
                    batch,
                    directory,
                    agents,
                    standbys: Vec::new(),
                };
                coordinate(transport.as_ref(), home, offers, None).await
            } else {
                replicate(transport, directory, agents, offers, standbys, witness).await
            }
        }
        Task::Follow { home, peers } => follow(transport, directory, agents, home, peers).await,
        Task::Work { offer, once } => {
            if let Some(updater) = agents.updater.clone() {
                updater.schedule();
            }
            work(transport.as_ref(), directory, &agents, *offer, once).await
        }
    }
}

fn whois<N: TailnetNode + 'static>(transport: Arc<TailscaleTransport<N>>) -> Whois {
    Arc::new(move |address| {
        let transport = Arc::clone(&transport);
        Box::pin(async move {
            let found = transport.node().whois(address).await.ok();
            found.map(|peer| peer.node_key.0)
        })
    })
}

fn restore<T: Transport>(
    transport: &T,
    store: impl Durable + 'static,
) -> Result<(Coordinator, Batch), RunError> {
    let store = Staged::new(store);
    let batch = store.batch();
    let coordinator = Coordinator::restore(
        transport.local_identity().clone(),
        transport.local_address(),
        store,
    )?;
    Ok((coordinator, batch))
}

fn open_replica<T: Transport>(
    transport: &T,
    directory: &Path,
    home: &str,
) -> Result<Link, RunError> {
    let store = Store::open(&directory.join("orbist.redb"))?;
    let topology = Topology {
        data_voters: vec![home.to_owned()],
        witness: None,
    };
    let name = &transport.local_identity().device_name;
    Ok(Link::new(Replica::open(name, store, topology)?))
}

fn remotes<T>(relay: &Relay, transport: &Arc<T>, peers: &[Peer]) -> Vec<Remote<T>> {
    peers
        .iter()
        .map(|peer| {
            Remote::new(
                relay.clone(),
                Arc::clone(transport),
                peer.name.clone(),
                peer.address,
                REPLICATION_DEADLINE,
            )
        })
        .collect()
}

fn admitted(peers: &[Peer]) -> impl Fn(&str) -> bool + Send + Sync + 'static {
    let names: Vec<String> = peers.iter().map(|peer| peer.name.clone()).collect();
    move |name: &str| names.iter().any(|known| known == name)
}

fn appoint<T: Transport + 'static>(
    home: &Link,
    peers: &mut [Remote<T>],
    standbys: &[Peer],
    witness: Option<&Peer>,
) {
    if home.lock().authority().is_none() {
        return;
    }
    for standby in standbys {
        let mut replica = home.lock();
        if !replica.topology().data_voters.contains(&standby.name)
            && let Err(error) = replica.readmit(&standby.name, peers)
        {
            eprintln!("standby {}: {error}", standby.name);
        }
    }
    if let Some(witness) = witness {
        let mut replica = home.lock();
        if replica.topology().witness.is_none()
            && let Err(error) = replica.appoint_witness(&witness.name, peers)
        {
            eprintln!("witness {}: {error}", witness.name);
        }
    }
}

fn replicated(home: &Link, standbys: &[Peer], witness: Option<&Peer>) -> bool {
    let replica = home.lock();
    let topology = replica.topology();
    !standbys.is_empty()
        && standbys.iter().all(|standby| {
            topology.data_voters.contains(&standby.name) && replica.holds(&standby.name)
        })
        && witness.is_none_or(|witness| topology.witness.as_ref() == Some(&witness.name))
}

fn announce(home: &Link, standbys: &[Peer], witness: Option<&Peer>) -> bool {
    let ready = replicated(home, standbys, witness);
    if ready {
        println!("replicated");
    }
    ready
}

async fn beat<T: Transport + 'static>(
    replica: Link,
    mut peers: Vec<Remote<T>>,
    standbys: Vec<Peer>,
    witness: Option<Peer>,
    mut announced: bool,
) {
    let mut watch = Watchdog::default();
    loop {
        tokio::time::sleep(HEARTBEAT_INTERVAL).await;
        let link = replica.clone();
        let (standbys_now, witness_now) = (standbys.clone(), witness.clone());
        let ticked = tokio::task::spawn_blocking(move || {
            appoint(&link, &mut peers, &standbys_now, witness_now.as_ref());
            let tick = watch.tick(&link, &mut peers, HEARTBEAT_INTERVAL);
            announced = announced || announce(&link, &standbys_now, witness_now.as_ref());
            (watch, peers, tick, announced)
        })
        .await;
        let Ok((kept, returned, tick, told)) = ticked else {
            return;
        };
        (watch, peers, announced) = (kept, returned, told);
        match tick {
            Ok(Tick::Elected(generation)) => println!("leading generation {generation}"),
            Ok(_) => {}
            Err(error) => eprintln!("{error}"),
        }
    }
}

async fn replicate<T>(
    transport: Arc<T>,
    directory: &Path,
    agents: Agents,
    offers: Vec<Offer>,
    standbys: Vec<Peer>,
    witness: Option<Peer>,
) -> Result<(), RunError>
where
    T: Transport + 'static,
    T::Connection: 'static,
{
    let relay = Relay::start()?;
    let home_name = transport.local_identity().device_name.clone();
    let replica = open_replica(transport.as_ref(), directory, &home_name)?;
    let followers: Vec<Peer> = standbys.iter().chain(&witness).cloned().collect();
    let link = replica.clone();
    let mut peers = remotes(&relay, &transport, &followers);
    let (standbys_now, witness_now) = (standbys.clone(), witness.clone());
    let announced = tokio::task::spawn_blocking(move || {
        appoint(&link, &mut peers, &standbys_now, witness_now.as_ref());
        announce(&link, &standbys_now, witness_now.as_ref())
    })
    .await
    .map_err(io::Error::other)?;
    tokio::spawn(beat(
        replica.clone(),
        remotes(&relay, &transport, &followers),
        standbys.clone(),
        witness,
        announced,
    ));
    let cluster = Cluster {
        relay,
        replica,
        others: followers,
        declared: standbys,
    };
    lead_or_follow(transport, directory, agents, cluster, offers).await
}

async fn follow<T>(
    transport: Arc<T>,
    directory: &Path,
    agents: Agents,
    home: Peer,
    mut others: Vec<Peer>,
) -> Result<(), RunError>
where
    T: Transport + 'static,
    T::Connection: 'static,
{
    let relay = Relay::start()?;
    let replica = open_replica(transport.as_ref(), directory, &home.name)?;
    others.push(home);
    let peers = remotes(&relay, &transport, &others);
    tokio::spawn(beat(replica.clone(), peers, Vec::new(), None, false));
    let cluster = Cluster {
        relay,
        replica,
        others,
        declared: Vec::new(),
    };
    lead_or_follow(transport, directory, agents, cluster, Vec::new()).await
}

struct Cluster {
    relay: Relay,
    replica: Link,
    others: Vec<Peer>,
    declared: Vec<Peer>,
}

async fn confirm_authority<T: Transport + 'static>(
    replica: &Link,
    mut peers: Vec<Remote<T>>,
) -> Result<(), RunError> {
    let link = replica.clone();
    tokio::task::spawn_blocking(move || {
        let mut replica = link.lock();
        if replica.authority().is_some()
            && let Err(error) = replica.replicate(&mut peers)
        {
            eprintln!("{error}");
        }
    })
    .await
    .map_err(io::Error::other)?;
    Ok(())
}

fn rollouts<T>(
    updater: Arc<Updater>,
    transport: &Arc<T>,
    relay: &Relay,
    replica: &Link,
    others: &[Peer],
) where
    T: Transport + 'static,
    T::Connection: 'static,
{
    let name = transport.local_identity().device_name.clone();
    let (answering, asked) = (Arc::clone(&updater), name.clone());
    replica.answer_members(move |caller, body| answering.answer(&asked, caller, body));
    let (relay, transport, peers) = (relay.clone(), Arc::clone(transport), others.to_vec());
    updater.schedule_fleet(Fleet {
        link: replica.clone(),
        name,
        members: peers.iter().map(|peer| peer.name.clone()).collect(),
        peers: Box::new(move || {
            peers
                .iter()
                .map(|peer| {
                    Remote::new(
                        relay.clone(),
                        Arc::clone(&transport),
                        peer.name.clone(),
                        peer.address,
                        ROLLOUT_DEADLINE,
                    )
                })
                .collect()
        }),
    });
}

async fn lead_or_follow<T>(
    transport: Arc<T>,
    directory: &Path,
    agents: Agents,
    cluster: Cluster,
    mut offers: Vec<Offer>,
) -> Result<(), RunError>
where
    T: Transport + 'static,
    T::Connection: 'static,
{
    let Cluster {
        relay,
        replica,
        others,
        declared,
    } = cluster;
    tokio::select! {
        confirmed = confirm_authority(&replica, remotes(&relay, &transport, &others)) => confirmed?,
        () = serve_replica(Arc::clone(&transport), replica.clone(), admitted(&others)) => return Ok(()),
    }
    if let Some(updater) = agents.updater.clone() {
        rollouts(updater, &transport, &relay, &replica, &others);
    }
    let admits = admitted(&others);
    loop {
        let held = replica.lock().authority();
        let term = if let Some(term) = held {
            term
        } else {
            let generation = replica.lock().generation();
            let (_, mut calls) = local::listen(directory, None)?;
            println!("listening {}", transport.local_address());
            orbist_trace::event!("fleet.following", "generation": generation);
            println!("following generation {generation}");
            let replication =
                serve_replica(Arc::clone(&transport), replica.clone(), admitted(&others));
            tokio::select! {
                () = replication => return Ok(()),
                term = elected(&replica, &mut calls) => term,
            }
        };
        orbist_trace::event!("fleet.leading", "generation": term);
        let voters = replica.lock().topology().data_voters.clone();
        let standbys = others
            .iter()
            .filter(|peer| {
                voters.contains(&peer.name) || declared.iter().any(|one| one.name == peer.name)
            })
            .cloned()
            .collect();
        let durable = Replicated::new(replica.clone(), remotes(&relay, &transport, &others));
        let (coordinator, batch) = restore(transport.as_ref(), durable)?;
        let home = Home {
            coordinator,
            batch,
            directory,
            agents: agents.clone(),
            standbys,
        };
        let role = Replicating {
            link: &replica,
            admits: &admits,
            term,
        };
        coordinate(
            transport.as_ref(),
            home,
            std::mem::take(&mut offers),
            Some(role),
        )
        .await?;
    }
}

async fn elected(replica: &Link, calls: &mut tokio::sync::mpsc::Receiver<local::Call>) -> u64 {
    loop {
        if let Some(term) = replica.lock().authority() {
            return term;
        }
        tokio::select! {
            () = tokio::time::sleep(ELECTION_POLL) => {}
            Some((_, reply, _)) = calls.recv() => {
                let reason = SessionError::NotLeader { leader: replica.lock().redirect().to_owned() }.to_string();
                reply.send(LocalReply::Refused { reason }).ok();
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Replicating<'a> {
    link: &'a Link,
    admits: &'a dyn Fn(&str) -> bool,
    term: u64,
}

impl Replicating<'_> {
    fn deposed(&self) -> bool {
        self.link.lock().authority() != Some(self.term)
    }
}

async fn pin<T: Transport>(transport: &T, unpinned: &mut Vec<Peer>, pins: &mut Vec<HomePin>) {
    let mut missing = Vec::new();
    for peer in unpinned.drain(..) {
        let dialed = tokio::time::timeout(PIN_TIMEOUT, transport.dial_unverified(peer.address));
        let found = dialed
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|connection| {
                let identity = connection.peer();
                (identity.device_name == peer.name
                    && identity.tailnet_id == transport.local_identity().tailnet_id)
                    .then(|| identity.clone())
            });
        match found {
            Some(identity) => pins.push(HomePin {
                identity,
                address: peer.address,
            }),
            None => missing.push(peer),
        }
    }
    *unpinned = missing;
}

#[derive(Clone)]
struct Agents {
    open_cloud: crate::OpenCloud,
    programs: Programs,
    actions: ToolServer,
    updater: Option<Arc<Updater>>,
    phone: Option<SocketAddr>,
    remote: Option<SocketAddr>,
    whois: Option<Whois>,
    relay: Option<Posting>,
    worker_flags: String,
}

struct Home<'a> {
    coordinator: Coordinator,
    batch: Batch,
    directory: &'a Path,
    agents: Agents,
    standbys: Vec<Peer>,
}

async fn desktop(command: Command) -> Result<(), RunError> {
    match command {
        Command::RequestDesktop {
            state,
            fingerprint,
            role,
        } => ask_local(state, LocalRequest::RequestDesktop { fingerprint, role }).await,
        Command::AllowDesktop {
            state,
            fingerprint,
            role,
        } => ask_local(state, LocalRequest::AllowDesktop { fingerprint, role }).await,
        Command::ForgetDesktop { state, fingerprint } => {
            ask_local(state, LocalRequest::ForgetDesktop { fingerprint }).await
        }
        Command::RemoteKey { state } => {
            println!("{}", remote::fingerprint(&state)?);
            Ok(())
        }
        Command::RemoteJoin { state, link, ssh } => Ok(remote::join(&state, &link, ssh.chosen())?),
        Command::RemoteLeave { state } => Ok(remote::leave(&state)?),
        Command::Remote { state, .. } => Ok(remote::proxy(&state).await?),
        _ => Ok(()),
    }
}

async fn ask_local(state: Option<PathBuf>, request: LocalRequest) -> Result<(), RunError> {
    let directory = state::directory(state, "coordinator")?;
    match local::call(&directory, &request).await? {
        LocalReply::Output(output) => println!("{output}"),
        LocalReply::Refused { reason } => return Err(io::Error::other(reason).into()),
        _ => {}
    }
    Ok(())
}

fn issue_offers(
    coordinator: &mut Coordinator,
    offers: Vec<Offer>,
    worker_flags: &str,
) -> Result<(), RunError> {
    for offer in offers {
        let lifetime = u64::try_from(OFFER_LIFETIME.as_millis()).unwrap_or(u64::MAX);
        let expires_at = Timestamp(now().0.saturating_add(lifetime));
        let token = coordinator
            .issue_offer_to(&offer.name, offer.role, expires_at, offer.pin)?
            .to_token()?;
        orbist_trace::event!("pairing.offer_issued", "device": offer.name.as_str());
        println!("offer {} {token}", offer.name);
        println!(
            "join {0}: orbist --headless worker{worker_flags} --name {0} --join -",
            offer.name
        );
    }
    Ok(())
}

async fn coordinate<T: Transport>(
    transport: &T,
    home: Home<'_>,
    offers: Vec<Offer>,
    replica: Option<Replicating<'_>>,
) -> Result<(), RunError> {
    orbist_trace::skip!("node.start records the coordinator start and issue_offers each offer");
    let (mut coordinator, mut standbys) = (home.coordinator, home.standbys);
    let (directory, agents) = (home.directory, home.agents);
    let mut pins = Vec::new();
    pin(transport, &mut standbys, &mut pins).await;
    coordinator.set_standbys(pins.clone());
    issue_offers(&mut coordinator, offers, &agents.worker_flags)?;
    let (mut service, mut reports) = Service::start(
        &mut coordinator,
        directory.to_owned(),
        agents.programs,
        agents.actions,
        home.batch,
        (agents.open_cloud)(directory)?,
    )?;
    let (callers, mut calls) = local::listen(directory, service.views())?;
    let desktops = remote::Gate {
        listen: agents.remote,
        tailnet: transport.local_address().ip(),
    };
    desktops
        .reach(directory, &coordinator, &callers, &mut service, None)
        .await?;
    let gate = agents.whois.map(|whois| Gate {
        listen: agents.phone,
        tailnet: transport.local_address().ip(),
        whois,
        relay: agents.relay.clone(),
        announce: true,
    });
    let mut phones = match &gate {
        Some(gate) if agents.phone.is_some() || phone::wanted(&coordinator) => {
            Some(gate.open(directory, &mut service).await?)
        }
        _ => None,
    };
    println!("listening {}", transport.local_address());
    let mut accepting = std::pin::pin!(transport.accept());
    let mut beat = tokio::time::interval(HEARTBEAT_INTERVAL);
    let mut workers = Workers::default();
    loop {
        let mut heartbeat = false;
        tokio::select! {
            accepted = &mut accepting => {
                accepting.set(transport.accept());
                match accepted {
                    Ok(connection) => {
                        session(&mut coordinator, connection, replica).await?;
                        if let Err(error) = execution::record_reported(&mut coordinator) {
                            eprintln!("cannot record what a device found: {error}");
                        }
                    }
                    Err(error) => eprintln!("{error}"),
                }
            }
            Some(job) = phone::next(&mut phones) => {
                job(&mut coordinator, &mut service);
                service.advance(&mut coordinator);
            }
            Some((request, reply, caller)) = calls.recv() => {
                if request == LocalRequest::Shutdown {
                    reply.send(LocalReply::Done).ok();
                    return Ok(());
                }
                if let Some(gate) = &gate
                    && phones.is_none()
                {
                    phones = gate.open_on_request(directory, &mut service, &request).await;
                }
                let asked = Some(&request);
                let reached = desktops.reach(directory, &coordinator, &callers, &mut service, asked);
                if let Err(error) = reached.await {
                    eprintln!("remote: cannot listen: {error}");
                }
                service.handle_as(&mut coordinator, request, reply, &caller);
                continue;
            }
            Some(report) = reports.recv() => service.take(&mut coordinator, report),
            _ = beat.tick() => {
                heartbeat = true;
                if let Some(updater) = &agents.updater
                    && let Err(error) = updater.lead_workers(&mut coordinator, &mut workers)
                {
                    eprintln!("cannot ask the workers to update: {error}");
                }
                if !standbys.is_empty() {
                    pin(transport, &mut standbys, &mut pins).await;
                    coordinator.set_standbys(pins.clone());
                }
            }
        }
        if replica.is_some_and(|role| role.deposed()) {
            return Ok(());
        }
        service.advance(&mut coordinator);
        if heartbeat {
            beat.reset();
        }
    }
}

async fn session<C: Connection>(
    coordinator: &mut Coordinator,
    connection: C,
    replica: Option<Replicating<'_>>,
) -> Result<(), RunError> {
    let name = connection.peer().device_name.clone();
    let exchange = async {
        match replica {
            None => serve(coordinator, &mut { connection }, now()).await,
            Some(role) => match route(connection, role.link, role.admits).await? {
                Some(mut device) => serve(coordinator, &mut device, now()).await,
                None => Ok(()),
            },
        }
    };
    match tokio::time::timeout(SESSION_TIMEOUT, exchange).await {
        Ok(Ok(()) | Err(SessionError::Net(NetError::Closed))) => {
            println!("session {name}: ok");
        }
        Ok(Err(error)) => {
            orbist_trace::event!("fleet.session_error", "refused": matches!(error, SessionError::Refused(_)));
            println!("session {name}: {error}");
        }
        Err(_) => {
            orbist_trace::event!("fleet.session_timeout");
            println!("session {name}: {}", NetError::TimedOut);
        }
    }
    Ok(())
}

async fn follow_orders<T: Transport>(
    transport: &T,
    device: &mut Device,
    updater: Option<&Updater>,
) {
    let Some(order) = device.take_control() else {
        return;
    };
    let DeviceControl::Update { version } = order.action else {
        return;
    };
    let followed = updater.map_or_else(
        || update::follow_without_feed(&version),
        |updater| updater.follow_version(&version),
    );
    device.report_control(order.id, followed.failure);
    if let Err(error) = device.sync(transport).await {
        eprintln!("cannot report the version: {error}");
    }
    if let Some(updater) = updater.filter(|_| followed.restart) {
        updater.relaunch();
    }
}

async fn work<T: Transport>(
    transport: &T,
    directory: &Path,
    agents: &Agents,
    offer: PairingOffer,
    once: bool,
) -> Result<(), RunError> {
    let mut previous = None;
    let mut connection = |state: &'static str| {
        if previous != Some(state) {
            orbist_trace::event!("worker.connection", "state": state);
            previous = Some(state);
        }
    };
    let ledger = Store::open(&directory.join("ledger.redb"))?;
    let mut device = Device::persistent(state::device_key(directory)?, offer.role, ledger)?;
    device.accept_offer(offer);
    device.set_drivers(execution::reports(&execution::discover(&agents.programs)));
    let mut enrolled = false;
    loop {
        match device.sync(transport).await {
            Ok(()) => {
                connection("connected");
                if !enrolled {
                    println!("enrolled");
                    enrolled = true;
                }
                if once {
                    return Ok(());
                }
                follow_orders(transport, &mut device, agents.updater.as_deref()).await;
            }
            Err(error) => {
                connection(match error {
                    SessionError::Refused(_) => "refused",
                    SessionError::NotLeader { .. } => "not_leader",
                    _ => "disconnected",
                });
                if once || matches!(error, SessionError::Refused(_)) {
                    return Err(error.into());
                }
                eprintln!("{error}");
            }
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
