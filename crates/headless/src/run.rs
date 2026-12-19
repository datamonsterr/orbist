mod hint;
mod home_link;
mod keyed;
mod pairing;
mod token;

use std::{
    env, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use orbist_engine::{
    execution::{self, Platform, Programs, ToolServer, service_unit},
    personal_cloud::{
        FleetProfile, RetirementMode, RetirementOptions, abort_retirement,
        emergency_revoke_machine, preview_retirement, retire_machine, retirement_status,
    },
    work::repository_identity,
};
use orbist_fleet::{
    Coordinator, CoordinatorError, Device, Durable, Link, Relay, Remote, Replica, ReplicaError,
    Replicated, SessionError, Tick, Topology, Watchdog,
    enrollment::{EnrollmentResponse, EnrollmentRetrievalOp},
    route, serve, serve_replica,
};
use orbist_net::{
    Connection, Direct, EmbeddedConfig, EmbeddedNode, KeyedTransport, LocalApi, NetError,
    RelayEndpoint, Roster, SystemNode, TailnetNode, TailscaleTransport, Transport,
};
use orbist_protocol::{
    DeviceControl, HomePin, LocalReply, LocalRequest, NodeKey, PairingOffer, PeerIdentity,
    ProtocolError, Refusal, TailnetId, Timestamp, workload,
};
use orbist_store::{Store, StoreError};

use crate::{
    args::{
        Cli, Command, EnrollArgs, NodeArgs, NodeKind, Offer, Peer, RelayArg, RetireAction,
        RetireModeArg, ServicePlatform,
    },
    enroll, local,
    loopback::LoopbackNode,
    mcp,
    phone::{self, Gate, Hosted, Posting, Whois},
    remote,
    service::Service,
    staged::{Batch, Staged},
    state::{self, StateError},
    transfer,
    update::{self, Fleet, Restart, Updater, Workers},
    worker::{self, Worker},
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
    #[error("{}{}", .0, hint::session_hint(.0))]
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
    orbist_trace::skip!("Prints a generated service unit without running it");
    let platform = match platform {
        ServicePlatform::Linux => Platform::Linux,
        ServicePlatform::Macos => Platform::MacOs,
        ServicePlatform::Windows => Platform::Windows,
    };
    let program = std::env::current_exe()?.display().to_string();
    let unit = service_unit(platform, &program, arguments);
    orbist_trace::err!("save as {} then run: {}", unit.file, unit.enable);
    orbist_trace::out!("{}", unit.contents.trim_end());
    Ok(())
}

fn store_system1_token(state: Option<PathBuf>, name: &str, remove: bool) -> Result<(), RunError> {
    orbist_trace::skip!("Stores a system1 credential, so nothing about it may be recorded");
    let directory = state::directory(state, "coordinator")?;
    Ok(execution::provider::store_token(
        &directory,
        name,
        read_token(remove)?,
    )?)
}

fn store_oidc_secret(state: Option<PathBuf>, provider: &str, remove: bool) -> Result<(), RunError> {
    orbist_trace::skip!("Stores a provider credential without logging its value");
    let directory = state::directory(state, "coordinator")?;
    Ok(crate::service::cloud::oidc::store(
        &directory,
        provider,
        read_token(remove)?,
    )?)
}

fn read_token(remove: bool) -> io::Result<Option<String>> {
    use std::io::{IsTerminal, Read};
    orbist_trace::skip!("Secret input must stay out of traces");
    Ok(if remove {
        None
    } else {
        let stdin = io::stdin();
        if stdin.is_terminal() {
            return Err(io::Error::other(
                "Pipe the token through stdin from a secret manager.",
            ));
        }
        let mut raw = zeroize::Zeroizing::new(String::new());
        stdin.lock().take(4099).read_to_string(&mut raw)?;
        if raw.len() > 4098 {
            return Err(io::Error::other("API token too long."));
        }
        let single = raw
            .strip_suffix("\r\n")
            .or_else(|| raw.strip_suffix('\n'))
            .unwrap_or(&raw);
        Some(single.to_owned())
    })
}

pub(crate) async fn run(
    cli: Cli,
    service_prefix: &[&str],
    restart: Restart,
    open_cloud: crate::OpenCloud,
) -> Result<(), RunError> {
    orbist_trace::skip!("CLI dispatch that hands off to the traced command handlers");
    crate::peers::mark_desktop_started(&cli.command);
    let (node, task) = match cli.command {
        Command::Config(options) => return crate::config::run(*options).await.map_err(Into::into),
        Command::OidcSecret {
            state,
            provider,
            remove,
        } => return store_oidc_secret(state, &provider, remove),
        Command::System1Token {
            state,
            name,
            remove,
        } => return store_system1_token(state, &name, remove),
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
            desktop_started: _,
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
        | Command::RemoteRoutes { .. }
        | Command::RemoteLeave { .. }
        | Command::Remote { .. }) => return desktop(command).await,
        Command::Status { state, json } => return crate::status::show(state, json).await,
        Command::WorkerConfigure {
            state,
            folder,
            project,
            driver,
            account,
            repository,
            revision,
            grants,
        } => {
            let directory = state::directory(state, "worker")?;
            let canonical = std::fs::canonicalize(&folder)?;
            let repository = match repository {
                Some(repository) => repository,
                None => repository_identity(&canonical)?,
            };
            let account = account.unwrap_or_else(|| format!("system-{driver}"));
            let profile = workload::Profile {
                project,
                repository,
                revision,
                driver,
                account,
                grants,
            };
            worker::configure(&directory.join("worker"), &canonical, &profile)?;
            return Ok(());
        }
        Command::Enroll(args) => return run_enroll(args).await,
        Command::Retire { action } => return run_retire(action),
        Command::Standby(follower) | Command::Witness(follower) => {
            let (home, peers) = (follower.home, follower.peers);
            (follower.node, Task::Follow { home, peers })
        }
        Command::Worker {
            mut node,
            join,
            join_file,
            once,
        } => {
            let token = token::resolve(join, join_file.as_deref(), node.name.as_deref())?;
            let offer = Box::new(pairing::resolve(&mut node, &token).await?);
            (node, Task::Work { offer, once })
        }
    };
    Box::pin(start_node(node, task, service_prefix, restart, open_cloud)).await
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
    if crate::peers::desktop_started() {
        crate::peers::hold(&directory);
    }
    if role == "coordinator" {
        orbist_trace::err!(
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
    let mut agents = Agents {
        pairing: None,
        open_cloud,
        programs,
        actions: actions(service_prefix, &directory)?,
        updater,
        phone: node.phone_listen,
        remote: node.remote_listen,
        remote_relays: relay_endpoints(node.remote_relays.clone()),
        enroll_listen: node.enroll_listen,
        whois: Some(Arc::new(|_| Box::pin(async { None }))),
        relay: node
            .phone_relay
            .as_deref()
            .map(|base| Arc::new(Hosted::new(base)) as Posting),
    };
    if let Task::Coordinate { offers, .. } = &mut task {
        let flags = token::flags(&node);
        for offer in offers {
            offer.worker_flags.clone_from(&flags);
        }
    }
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
            let lan = node.kind == NodeKind::Lan;
            let transport = keyed::bind(node, port, &directory, &mut task).await?;
            if lan {
                agents.pairing = Some(transport.roster().clone());
            }
            Box::pin(perform(Arc::new(transport), &directory, agents, task)).await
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
    orbist_trace::skip!("Dispatches top-level headless run modes whose handlers trace transitions");
    match task {
        Task::Coordinate {
            offers,
            standbys,
            witness,
        } => {
            if standbys.is_empty() && witness.is_none() {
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
            #[cfg(target_os = "linux")]
            let capture = offer.role.runs_work();
            let running = work(transport.as_ref(), directory, &agents, *offer, once);
            #[cfg(target_os = "linux")]
            if capture {
                let mut running = Box::pin(running);
                let root = directory.join("worker");
                let listener = Box::pin(crate::service::suspend::listen(async || {
                    let directory = root.clone();
                    let saved =
                        tokio::task::spawn_blocking(move || Worker::before_sleep(&directory)).await;
                    orbist_trace::event!("worker.before_sleep", "success":matches!(saved,Ok(Ok(()))));
                    true
                }));
                tokio::select! {
                    outcome = &mut running => return outcome,
                    result = listener => if let Err(error) = result {
                        orbist_trace::err!("Cannot watch for sleep: {error}");
                    }
                }
                return running.await;
            }
            running.await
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
    orbist_trace::skip!("Startup storage setup, leadership changes traced in run");
    let store = Store::open(&directory.join("orbist.redb"))?;
    let topology = Topology {
        data_voters: vec![home.to_owned()],
        witness: None,
    };
    let name = &transport.local_identity().device_name;
    let mut replica = Replica::open(name, store, topology)?;
    replica.accept_moves_into(directory.join("staging"));
    Ok(Link::new(replica))
}

const MANAGED_VOTER: &str = "orbist-managed-witness";

fn managed_voter(directory: &Path) -> Result<orbist_fleet::RemoteWitness, RunError> {
    use orbist_cloud::{DirSecrets, Https, Id, OrbistManaged, Secrets};
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config {
        endpoint: String,
        workspace: String,
        data_voters: [String; 2],
    }
    orbist_trace::skip!("Local witness configuration contains scoped secrets");
    let vault = Arc::new(DirSecrets::new(directory.join("witness")));
    let config = vault.secret("config").map_err(io::Error::other)?;
    let cfg: Config = serde_json::from_str(&config).map_err(io::Error::other)?;
    let key = vault.secret("ballot-key").map_err(io::Error::other)?;
    if key.len() < 32
        || !cfg.endpoint.starts_with("https://")
        || cfg.data_voters[0] == cfg.data_voters[1]
        || cfg
            .data_voters
            .iter()
            .any(|v| v == MANAGED_VOTER || v.is_empty())
    {
        return Err(io::Error::other("Invalid managed witness configuration").into());
    }
    let backend = OrbistManaged::connect(
        Id::default(),
        Box::new(Https::new(&cfg.endpoint).map_err(io::Error::other)?),
        vault,
        "session",
    );
    let topology = Topology {
        data_voters: cfg.data_voters.into(),
        witness: Some(MANAGED_VOTER.to_owned()),
    };
    Ok(
        orbist_fleet::RemoteWitness::new(
            cfg.workspace,
            MANAGED_VOTER,
            &topology,
            Arc::new(backend),
        )
        .with_key(key.as_bytes()),
    )
}

fn remotes<T>(
    directory: &Path,
    relay: &Relay,
    transport: &Arc<T>,
    peers: &[Peer],
) -> Result<Vec<Remote<T>>, RunError> {
    orbist_trace::skip!("Build replication routes with an optional voting-only provider");
    peers
        .iter()
        .map(|peer| {
            let remote = Remote::new(
                relay.clone(),
                Arc::clone(transport),
                peer.name.clone(),
                peer.address,
                REPLICATION_DEADLINE,
            );
            if peer.name == MANAGED_VOTER {
                Ok(remote.voting_only(managed_voter(directory)?))
            } else {
                Ok(remote)
            }
        })
        .collect()
}

fn admitted(peers: &[Peer]) -> impl Fn(&str) -> bool + Send + Sync + 'static {
    orbist_trace::skip!("Managed voters have no incoming replica or data route");
    let names: Vec<String> = peers
        .iter()
        .filter(|peer| peer.name != MANAGED_VOTER)
        .map(|peer| peer.name.clone())
        .collect();
    move |name: &str| names.iter().any(|known| known == name)
}

fn appoint<T: Transport + 'static>(
    home: &Link,
    peers: &mut [Remote<T>],
    standbys: &[Peer],
    witness: Option<&Peer>,
) {
    orbist_trace::skip!("The coordinator records the appointment after commit");
    if home.lock().authority().is_none() {
        return;
    }
    for standby in standbys {
        let mut replica = home.lock();
        if !replica.topology().data_voters.contains(&standby.name)
            && let Err(error) = replica.readmit(&standby.name, peers)
        {
            orbist_trace::err!("standby {}: {error}", standby.name);
        }
    }
    if let Some(witness) = witness {
        let mut replica = home.lock();
        if replica.topology().witness.is_none()
            && let Err(error) = replica.appoint_witness(&witness.name, peers)
        {
            orbist_trace::err!("witness {}: {error}", witness.name);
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
    orbist_trace::skip!("Prints the listening address for operators");
    let ready = replicated(home, standbys, witness);
    if ready {
        orbist_trace::out!("replicated");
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
    orbist_trace::skip!("Watchdog ticks trace quorum loss and replica transitions in fleet");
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
            Ok(Tick::Elected(generation)) => orbist_trace::out!("leading generation {generation}"),
            Ok(_) => {}
            Err(error) => orbist_trace::err!("replica tick: {error}"),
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
    orbist_trace::skip!(
        "Replication setup, elections and confirmed transitions trace in the fleet layer"
    );
    let relay = Relay::start()?;
    let home_name = transport.local_identity().device_name.clone();
    let replica = open_replica(transport.as_ref(), directory, &home_name)?;
    let followers: Vec<Peer> = standbys.iter().chain(&witness).cloned().collect();
    let link = replica.clone();
    let mut peers = remotes(directory, &relay, &transport, &followers)?;
    let (standbys_now, witness_now) = (standbys.clone(), witness.clone());
    let announced = tokio::task::spawn_blocking(move || {
        appoint(&link, &mut peers, &standbys_now, witness_now.as_ref());
        announce(&link, &standbys_now, witness_now.as_ref())
    })
    .await
    .map_err(io::Error::other)?;
    tokio::spawn(beat(
        replica.clone(),
        remotes(directory, &relay, &transport, &followers)?,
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
    Box::pin(lead_or_follow(
        transport, directory, agents, cluster, offers,
    ))
    .await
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
    orbist_trace::skip!(
        "Replication setup, elections and confirmed transitions trace in the fleet layer"
    );
    let relay = Relay::start()?;
    let replica = open_replica(transport.as_ref(), directory, &home.name)?;
    others.push(home);
    let peers = remotes(directory, &relay, &transport, &others)?;
    tokio::spawn(beat(replica.clone(), peers, Vec::new(), None, false));
    let cluster = Cluster {
        relay,
        replica,
        others,
        declared: Vec::new(),
    };
    Box::pin(lead_or_follow(
        transport,
        directory,
        agents,
        cluster,
        Vec::new(),
    ))
    .await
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
    orbist_trace::skip!("Startup replication; Link::confirm traces an unconfirmed authority");
    let link = replica.clone();
    tokio::task::spawn_blocking(move || {
        let mut replica = link.lock();
        if replica.authority().is_some()
            && let Err(error) = replica.replicate(&mut peers)
        {
            orbist_trace::err!("{error}");
        }
        drop(replica);
        link.confirm(&peers);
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
    orbist_trace::skip!(
        "Replication setup, elections and confirmed transitions trace in the fleet layer"
    );
    let Cluster {
        relay,
        replica,
        others,
        declared,
    } = cluster;
    tokio::select! {
        confirmed = confirm_authority(&replica, remotes(directory,&relay, &transport, &others)?) => confirmed?,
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
            let durable = Replicated::new(
                replica.clone(),
                remotes(directory, &relay, &transport, &others)?,
            );
            let (mut follower, batch) = restore(transport.as_ref(), durable)?;
            let (mut service, _reports) = Service::start(
                &mut follower,
                directory.to_owned(),
                agents.programs.clone(),
                agents.actions.clone(),
                batch,
                crate::CloudRuntime::default(),
            )?;
            let (_, mut calls) = local::listen(directory, service.views())?;
            let mut standby_agents = agents.clone();
            standby_agents.relay = None;
            let (gate, mut phones) = open_phones(
                &standby_agents,
                transport.local_address().ip(),
                directory,
                &follower,
                &mut service,
            )
            .await?;
            orbist_trace::out!("listening {}", transport.local_address());
            orbist_trace::event!("fleet.following", "generation": generation);
            orbist_trace::out!("following generation {generation}");
            let replication =
                serve_replica(Arc::clone(&transport), replica.clone(), admitted(&others));
            let outcome = tokio::select! {
                () = replication => None,
                term = elected(&replica,&mut follower,&mut service,&mut phones,&mut calls,gate.as_ref(),!declared.is_empty()) => term,
            };
            let Some(term) = outcome else {
                return Ok(());
            };
            term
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
        let durable = Replicated::new(
            replica.clone(),
            remotes(directory, &relay, &transport, &others)?,
        );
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

fn shutdown_allowed(request: &LocalRequest, home: &Coordinator, service: &Service) -> bool {
    use orbist_engine::desktop::runs;
    orbist_trace::skip!("The restartable check records each idle decision");
    match request {
        LocalRequest::Shutdown => true,
        LocalRequest::ShutdownIfIdle { watching } => {
            let states = runs(home)
                .ok()
                .map(|runs| runs.into_iter().map(|run| run.state).collect::<Vec<_>>());
            crate::peers::restartable(
                (crate::peers::desktop_started(), crate::peers::locked()),
                service.signing_in(),
                (
                    crate::peers::attached(),
                    usize::try_from(*watching).unwrap_or(usize::MAX),
                ),
                states.as_deref(),
            )
        }
        _ => false,
    }
}

async fn elected(
    replica: &Link,
    home: &mut Coordinator,
    service: &mut Service,
    phones: &mut Option<tokio::sync::mpsc::Receiver<phone::Job>>,
    calls: &mut tokio::sync::mpsc::Receiver<local::Call>,
    gate: Option<&Gate>,
    returning_home: bool,
) -> Option<u64> {
    orbist_trace::skip!("Follower loop accepts authorized status and explicit takeover requests");
    let mut announced = false;
    loop {
        if !announced {
            if phones.is_none()
                && let Some(gate) = gate
                && phone::wanted(home)
            {
                let dir = service.directory().to_path_buf();
                *phones = gate.open(&dir, service).await.ok();
            }
            if let Some(door) = service.door() {
                replica.lock().phone_endpoint(
                    door.pin.clone(),
                    door.advertised.iter().take(9).copied().collect(),
                );
                announced = true;
            }
        }
        if let Some(term) = replica.lock().authority() {
            return Some(term);
        }
        tokio::select! {
            ()=tokio::time::sleep(ELECTION_POLL)=>{}
            Some(job)=phone::next(phones)=>job(home,service),
            Some((request,reply,caller,completion))=calls.recv()=> {
                if caller.origin() == "local" && shutdown_allowed(&request, home, service) {
                    local::acknowledge_shutdown(reply, completion).await;
                    return None;
                }
                if returning_home {
                    reply.send(Service::stale(home)).ok();
                } else {
                    service.handle_as(home,request,reply,&caller);
                }
            },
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
    pairing: Option<Roster>,
    open_cloud: crate::OpenCloud,
    programs: Programs,
    actions: ToolServer,
    updater: Option<Arc<Updater>>,
    phone: Option<SocketAddr>,
    remote: Option<SocketAddr>,
    remote_relays: Vec<RelayEndpoint>,
    enroll_listen: Option<SocketAddr>,
    whois: Option<Whois>,
    relay: Option<Posting>,
}

fn relay_endpoints(relays: Vec<RelayArg>) -> Vec<RelayEndpoint> {
    orbist_trace::skip!(
        "relay_endpoints is a pure decision or conversion and the caller records the outcome"
    );
    relays
        .into_iter()
        .enumerate()
        .map(|(index, relay)| relay.into_endpoint(index == 0))
        .collect()
}

struct Home<'a> {
    coordinator: Coordinator,
    batch: Batch,
    directory: &'a Path,
    agents: Agents,
    standbys: Vec<Peer>,
}

async fn desktop(command: Command) -> Result<(), RunError> {
    orbist_trace::skip!(
        "Desktop entry point that wires services together; services trace their own transitions"
    );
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
            orbist_trace::out!("{}", remote::fingerprint(&state)?);
            Ok(())
        }
        Command::RemoteJoin {
            state,
            link,
            ssh,
            relays,
            no_relay,
        } => Ok(remote::join_with_routes(
            &state,
            &link,
            ssh.chosen(),
            relay_endpoints(relays),
            !no_relay,
        )?),
        Command::RemoteRoutes {
            state,
            ssh,
            relays,
            relay_enabled,
        } => {
            let chosen_ssh = ssh.chosen();
            if chosen_ssh.is_none()
                && relays.is_empty()
                && let Some(enabled) = relay_enabled
            {
                return Ok(remote::set_relay_enabled(&state, enabled)?);
            }
            let current = remote::saved_routes(&state)?;
            let next_ssh = chosen_ssh.or(current.ssh);
            let next_relays = if relays.is_empty() {
                current.relays
            } else {
                relay_endpoints(relays)
            };
            let next_enabled = relay_enabled.unwrap_or(current.relay_enabled);
            Ok(remote::configure_routes(
                &state,
                next_ssh,
                next_relays,
                next_enabled,
            )?)
        }
        Command::RemoteLeave { state } => Ok(remote::leave(&state)?),
        Command::Remote { state, .. } => {
            home_link::require(&state)?;
            Ok(remote::proxy(&state).await?)
        }
        _ => Ok(()),
    }
}

async fn ask_local(state: Option<PathBuf>, request: LocalRequest) -> Result<(), RunError> {
    orbist_trace::skip!("The service records the request and its result");
    let directory = state::directory(state, "coordinator")?;
    match local::call(&directory, &request).await? {
        LocalReply::Output(output) => orbist_trace::out!("{output}"),
        LocalReply::Refused { reason } => return Err(io::Error::other(reason).into()),
        _ => {}
    }
    Ok(())
}

fn issue_offers(coordinator: &mut Coordinator, offers: Vec<Offer>) -> Result<(), RunError> {
    for offer in offers {
        let lifetime = u64::try_from(OFFER_LIFETIME.as_millis()).unwrap_or(u64::MAX);
        let expires_at = Timestamp(now().0.saturating_add(lifetime));
        let token = coordinator
            .issue_offer_to(&offer.name, offer.role, expires_at, offer.pin)?
            .to_token()?;
        orbist_trace::event!("pairing.offer_issued", "device": offer.name.as_str());
        orbist_trace::out!("offer {} {token}", offer.name);
        orbist_trace::out!(
            "join {0}: orbist --headless worker{1} --name {0} --join -",
            offer.name,
            offer.worker_flags
        );
    }
    Ok(())
}

async fn coordinate_heartbeat<T: Transport>(
    transport: &T,
    coordinator: &mut Coordinator,
    agents: &Agents,
    workers: &mut Workers,
    standbys: &mut Vec<Peer>,
    pins: &mut Vec<HomePin>,
) {
    orbist_trace::skip!("Frequent coordinator heartbeat tick");
    if let Err(error) = orbist_engine::desktop::resume_pools(coordinator, now().0 / 1000) {
        orbist_trace::err!("cannot resume held account turns: {error}");
    }
    if let Some(updater) = &agents.updater
        && let Err(error) = updater.lead_workers(coordinator, workers)
    {
        orbist_trace::err!("cannot ask the workers to update: {error}");
    }
    if !standbys.is_empty() {
        pin(transport, standbys, pins).await;
        coordinator.set_standbys(pins.clone());
    }
}

async fn open_phones(
    agents: &Agents,
    tailnet: std::net::IpAddr,
    directory: &Path,
    coordinator: &Coordinator,
    service: &mut Service,
) -> Result<
    (
        Option<Gate>,
        Option<tokio::sync::mpsc::Receiver<phone::Job>>,
    ),
    RunError,
> {
    orbist_trace::skip!(
        "open_phones is a storage helper and its caller records the resulting transition"
    );
    let gate = agents.whois.clone().map(|whois| Gate {
        listen: agents.phone,
        tailnet,
        whois,
        relay: agents.relay.clone(),
        announce: true,
        network: service.network_gate(),
    });
    let phones = match &gate {
        Some(gate) if agents.phone.is_some() || phone::wanted(coordinator) => {
            Some(gate.open(directory, service).await?)
        }
        _ => None,
    };
    Ok((gate, phones))
}

#[allow(clippy::too_many_lines)]
async fn coordinate<T: Transport>(
    transport: &T,
    home: Home<'_>,
    offers: Vec<Offer>,
    replica: Option<Replicating<'_>>,
) -> Result<(), RunError> {
    orbist_trace::skip!("Coordinator loop; the handlers it calls trace each transition");
    let (mut coordinator, mut standbys) = (home.coordinator, home.standbys);
    let (directory, agents) = (home.directory, home.agents);
    let mut pins = Vec::new();
    pin(transport, &mut standbys, &mut pins).await;
    coordinator.set_standbys(pins.clone());
    issue_offers(&mut coordinator, offers)?;
    let (mut service, mut reports) = Service::start(
        &mut coordinator,
        directory.to_owned(),
        agents.programs.clone(),
        agents.actions.clone(),
        home.batch,
        (agents.open_cloud)(directory)?,
    )?;
    if let Some(updater) = agents.updater.clone() {
        updater.bind_network(service.network_gate());
        if replica.is_none() {
            updater.schedule();
        }
    }
    let (callers, mut calls) = local::listen(directory, service.views())?;
    let desktops = remote::Gate {
        listen: agents.remote,
        tailnet: transport.local_address().ip(),
        relays: agents.remote_relays.clone(),
        network: service.network_gate(),
    };
    desktops
        .reach(directory, &coordinator, &callers, &mut service, None)
        .await?;
    let mut enroll_calls = open_enrollment(directory, agents.enroll_listen).await?;
    let (gate, mut phones) = open_phones(
        &agents,
        transport.local_address().ip(),
        directory,
        &coordinator,
        &mut service,
    )
    .await?;
    let pairing =
        pairing::listen(directory, transport.local_address(), agents.pairing.clone()).await?;
    let mut joining = std::pin::pin!(pairing::next(pairing.as_ref()));
    orbist_trace::out!("listening {}", transport.local_address());
    let mut accepting = std::pin::pin!(transport.accept());
    let mut beat = tokio::time::interval(HEARTBEAT_INTERVAL);
    let mut workers = Workers::default();
    let mut contacts = crate::status::Contacts::default();
    loop {
        let mut heartbeat = false;
        tokio::select! {
            request = &mut joining => {
                request?.issue(&mut coordinator)?;
                joining.set(pairing::next(pairing.as_ref()));
            }
            accepted = &mut accepting => {
                accepting.set(transport.accept());
                match accepted {
                    Ok(connection) => {
                        session(&mut coordinator, &mut contacts, connection, replica).await?;
                        if let Err(error) = execution::record_reported(&mut coordinator) {
                            orbist_trace::err!("cannot record what a device found: {error}");
                        }
                    }
                    Err(error) => orbist_trace::err!("{error}"),
                }
            }
            Some(job) = phone::next(&mut phones) => {
                job(&mut coordinator, &mut service);
            }
            Some((request, reply)) = next_enrollment(&mut enroll_calls) => {
                reply.send(enroll::handle_wire_request(&mut coordinator, request, now())).ok();
            }
            Some((request, reply, caller, completion)) = calls.recv() => {
                if caller.origin() == "local" && shutdown_allowed(&request, &coordinator, &service) {
                    local::acknowledge_shutdown(reply, completion).await;
                    return Ok(());
                }
                if request == LocalRequest::Status {
                    let view = contacts.view(&coordinator, now().0, HEARTBEAT_INTERVAL);
                    reply.send(LocalReply::Status(view)).ok();
                    continue;
                }
                if let Some(gate) = &gate && phones.is_none() {
                    phones = gate.open_on_request(directory, &mut service, &request).await;
                }
                if let Err(error) = desktops
                    .reach(directory, &coordinator, &callers, &mut service, Some(&request))
                    .await
                {
                    orbist_trace::err!("remote: cannot listen: {error}");
                }
                service.handle_as(&mut coordinator, request, reply, &caller);
                continue;
            }
            Some(report) = reports.recv() => service.take(&mut coordinator, report),
            _ = beat.tick() => {
                heartbeat = true;
                Service::advance_home_moves(&mut coordinator);
                coordinate_heartbeat(
                    transport,
                    &mut coordinator,
                    &agents,
                    &mut workers,
                    &mut standbys,
                    &mut pins,
                )
                .await;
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
    contacts: &mut crate::status::Contacts,
    connection: C,
    replica: Option<Replicating<'_>>,
) -> Result<(), RunError> {
    let name = connection.peer().device_name.clone();
    let node = connection.peer().node_key.clone();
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
            orbist_trace::out!("session {name}: ok");
        }
        Ok(Err(error)) => {
            orbist_trace::event!("fleet.session_error", "refused": matches!(error, SessionError::Refused { .. }));
            orbist_trace::out!("session {name}: {error}");
            contacts.failed(&node, now().0, error.to_string());
        }
        Err(_) => {
            orbist_trace::event!("fleet.session_timeout");
            orbist_trace::out!("session {name}: {}", NetError::TimedOut);
            contacts.failed(&node, now().0, NetError::TimedOut.to_string());
        }
    }
    Ok(())
}

type WorkerLogin = (u64, std::sync::mpsc::Receiver<bool>);

async fn follow_orders<T: Transport>(
    login: &mut Option<WorkerLogin>,
    worker: Option<&mut Worker>,
    directory: &Path,
    agents: &Agents,
    transport: &T,
    device: &mut Device,
    updater: Option<&Updater>,
) {
    let Some(order) = device.take_control() else {
        if let Some((id, result)) = login
            && let Ok(success) = result.try_recv()
        {
            device.report_control(*id, (!success).then(|| "Sign-in failed".into()));
            *login = None;
        }
        return;
    };
    match order.action {
        DeviceControl::Configure { values } => {
            let revision = order.id & !orbist_protocol::control::CONFIG_BIT;
            let result = values
                .get(&orbist_protocol::control::SettingKey::Reference)
                .is_none_or(|reference| reference.pi_provider().is_none())
                .then_some(())
                .ok_or_else(|| "unsupported setting".to_owned())
                .and_then(|()| {
                    orbist_engine::desktop::install_revision(directory, revision, &values)
                })
                .and_then(|()| {
                    worker
                        .ok_or("Worker unavailable")?
                        .load_device_cap(directory)
                        .map_err(|_| "Install failed".to_owned())
                });
            device.report_control(order.id, result.err().map(|_| "Install failed".into()));
        }
        DeviceControl::SignInCodex => {
            match crate::account_sign_in::worker_login(directory, &agents.programs) {
                Ok(result) => *login = Some((order.id, result)),
                Err(_) => device.report_control(order.id, Some("Sign-in failed".into())),
            }
        }
        DeviceControl::Update { version } => {
            orbist_trace::event!("worker.control_update");
            let followed = updater.map_or_else(
                || update::follow_without_feed(&version),
                |updater| updater.follow_version(&version),
            );
            device.report_control(order.id, followed.failure);
            if let Err(error) = device.sync(transport).await {
                orbist_trace::err!("cannot report the version: {error}");
            }
            if let Some(updater) = updater.filter(|_| followed.restart) {
                updater.relaunch();
            }
        }
        DeviceControl::Restart => {
            orbist_trace::event!("worker.control_restart", "configured": updater.is_some());
            let failure = updater
                .is_none()
                .then(|| "restart is not configured on this computer".to_owned());
            device.report_control(order.id, failure);
            if let Err(error) = device.sync(transport).await {
                orbist_trace::err!("cannot report the restart: {error}");
            }
            if let Some(updater) = updater {
                updater.relaunch();
            }
        }
        DeviceControl::Reclaim { target } => {
            orbist_trace::event!("worker.control_reclaim", "target": target);
            let mut cache = orbist_engine::health::host::DirCache::new(directory.join("cache"));
            let result = orbist_engine::health::reclaim(&mut cache, [target]);
            let outcome = format!("reclaimed:{}:{}", result.bytes, result.skipped.len());
            device.report_control_outcome(order.id, None, Some(outcome));
            if let Err(error) = device.sync(transport).await {
                orbist_trace::err!("cannot report reclaim outcome: {error}");
            }
        }
        DeviceControl::LimitConcurrency { limit } => {
            orbist_trace::event!("worker.control_limit", "limit": limit);
            device.report_control_outcome(order.id, None, Some(format!("limit:{limit}")));
            if let Err(error) = device.sync(transport).await {
                orbist_trace::err!("cannot report concurrency limit: {error}");
            }
        }
    }
}

struct WorkerHealth {
    boot: u64,
    sequence: u64,
    last_ms: Option<u64>,
    os: orbist_engine::setup::TargetOs,
    cores: u32,
    probe: Option<tokio::task::JoinHandle<Option<orbist_engine::health::host::Reading>>>,
}

impl WorkerHealth {
    fn new() -> Self {
        orbist_trace::skip!("Initializes non-blocking worker host pressure probe state");
        let os = if cfg!(windows) {
            orbist_engine::setup::TargetOs::Windows
        } else if cfg!(target_os = "macos") {
            orbist_engine::setup::TargetOs::MacOs
        } else {
            orbist_engine::setup::TargetOs::Linux
        };
        let cores =
            std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(1));
        Self {
            boot: now().0 / 1000,
            sequence: 0,
            last_ms: None,
            os,
            cores,
            probe: None,
        }
    }

    async fn poll(&mut self, device: &mut Device, worker: Option<&Worker>) {
        orbist_trace::skip!(
            "Polls host pressure asynchronously without blocking worker heartbeats or failover"
        );
        if self
            .probe
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
            && let Some(handle) = self.probe.take()
        {
            self.last_ms = Some(now().0);
            if let Some(reading) = handle.await.ok().flatten() {
                self.sequence = self.sequence.saturating_add(1);
                let ts_ms = now().0;
                if let Some(worker) = worker {
                    worker.trace_health(reading.free_mib);
                }
                device.set_health(orbist_protocol::HealthReport {
                    boot: self.boot,
                    sequence: self.sequence,
                    observed: ts_ms / 1000,
                    revision: self.sequence,
                    free_mib: reading.free_mib,
                    battery_percent: reading.battery_percent,
                    external_power: reading.battery_percent.is_none(),
                    celsius: u16::from(reading.celsius),
                    cores: self.cores,
                    agents: 0,
                    builds: 0,
                    applied_revision: Some(self.sequence.to_string()),
                    last_verified_ms: Some(ts_ms),
                });
            }
        }
        let now_ts = now().0;
        if self.probe.is_none()
            && self
                .last_ms
                .is_none_or(|prev| now_ts.saturating_sub(prev) >= 15_000)
        {
            let os = self.os;
            self.probe = Some(tokio::task::spawn_blocking(move || {
                orbist_engine::health::host::read_pressure(
                    os,
                    &orbist_engine::inventory::host::System,
                )
                .ok()
            }));
        }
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
    let route_label = if offer.home.identity.tailnet_id.0 == "local" {
        "Direct".to_owned()
    } else {
        "Tailscale".to_owned()
    };
    device.set_route(route_label);
    device.accept_offer(offer);
    device.set_drivers(execution::reports(&execution::discover(&agents.programs)));
    let root = directory.join("worker");
    let mut worker = if device.role().runs_work() {
        let node = transport.local_identity().node_key.clone();
        let mut worker = Worker::open(&root, &agents.programs, &node)?;
        worker.load_device_cap(directory)?;
        transfer::cleanup(&root)?;
        Some(worker)
    } else {
        None
    };
    let mut enrolled = false;
    let mut login = None;
    let mut health = WorkerHealth::new();
    loop {
        health.poll(&mut device, worker.as_ref()).await;
        let synced = match worker.as_mut() {
            Some(worker) => {
                let poll = worker.poll(&mut device, now().0)?;
                match device.sync_work(transport, Some(&poll)).await {
                    Ok(batch) => {
                        if let Some(batch) = batch {
                            let offered = batch.order.is_some();
                            worker.receive(&mut device, batch)?;
                            if offered && worker.awaiting_launch() {
                                continue;
                            }
                        }
                        Ok(())
                    }
                    Err(error) => Err(error),
                }
            }
            None => device.sync(transport).await,
        };
        match synced {
            Ok(()) => {
                connection("connected");
                if !enrolled {
                    orbist_trace::out!("enrolled");
                    enrolled = true;
                }
                if once {
                    return Ok(());
                }
                follow_orders(
                    &mut login,
                    worker.as_mut(),
                    directory,
                    agents,
                    transport,
                    &mut device,
                    agents.updater.as_deref(),
                )
                .await;
            }
            Err(error) => {
                connection(match error {
                    SessionError::Refused { .. } => "refused",
                    SessionError::NotLeader { .. } => "not_leader",
                    _ => "disconnected",
                });
                if once
                    || matches!(error, SessionError::Refused { reason, .. } if !matches!(reason, Refusal::StorageUnavailable | Refusal::StaleGeneration))
                {
                    return Err(error.into());
                }
                orbist_trace::err!("{error}");
            }
        }
        tokio::time::sleep(crate::status::beat_interval(HEARTBEAT_INTERVAL)).await;
    }
}

fn now() -> Timestamp {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Timestamp(u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX))
}

type EnrollCall = (
    enroll::EnrollWireRequest,
    tokio::sync::oneshot::Sender<enroll::EnrollWireReply>,
);

async fn open_enrollment(
    directory: &Path,
    address: Option<SocketAddr>,
) -> Result<Option<tokio::sync::mpsc::Receiver<EnrollCall>>, RunError> {
    orbist_trace::skip!(
        "open_enrollment is a storage helper and its caller records the resulting transition"
    );
    match address {
        Some(address) => Ok(Some(listen_enrollment(directory, address).await?)),
        None => Ok(None),
    }
}

async fn listen_enrollment(
    directory: &Path,
    address: SocketAddr,
) -> Result<tokio::sync::mpsc::Receiver<EnrollCall>, RunError> {
    orbist_trace::skip!(
        "Enrollment listener loop; accepted enrollments are traced in finish_enroll"
    );
    let key = remote::device_key(directory)?;
    let pin = key.fingerprint()?;
    let identity = remote::keyed(&pin, "home");
    let transport =
        Arc::new(KeyedTransport::bind(Direct, identity, key, Roster::default(), address).await?);
    orbist_trace::out!("enroll {}", transport.local_address());
    let (sender, receiver) = tokio::sync::mpsc::channel::<EnrollCall>(32);
    tokio::spawn(async move {
        loop {
            match transport.accept_unverified().await {
                Ok(mut connection) => {
                    let sender = sender.clone();
                    tokio::spawn(async move {
                        while let Ok(request) =
                            enroll::recv_enroll_frame::<enroll::EnrollWireRequest>(&mut connection)
                                .await
                        {
                            let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                            if sender.send((request, reply_tx)).await.is_err() {
                                return;
                            }
                            let Ok(reply) = reply_rx.await else {
                                return;
                            };
                            if enroll::send_enroll_frame(&mut connection, &reply)
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    });
                }
                Err(error) => {
                    orbist_trace::err!("enroll: {error}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    });
    Ok(receiver)
}

async fn next_enrollment(
    receiver: &mut Option<tokio::sync::mpsc::Receiver<EnrollCall>>,
) -> Option<EnrollCall> {
    orbist_trace::skip!("Waits for the next enrollment request in a loop");
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

async fn finish_enroll<C: Connection>(
    directory: &Path,
    connection: &mut C,
    prepared: enroll::PreparedEnrollment,
    claim: bool,
    status: bool,
) -> Result<(), RunError> {
    orbist_trace::event!("enroll.finished");
    match prepared {
        enroll::PreparedEnrollment::Created { state, request } => {
            let response = enroll::exchange_wire_request(
                connection,
                &enroll::EnrollWireRequest::Submit(request),
            )
            .await
            .map_err(io::Error::other)?;
            orbist_trace::out!(
                "{}",
                serde_json::to_string(&serde_json::json!({
                    "request_id": state.request_id,
                    "compare_code": state.compare_code,
                    "worker_fingerprint": state.worker_fingerprint,
                    "response": response,
                }))
                .map_err(io::Error::other)?
            );
        }
        enroll::PreparedEnrollment::Resumed(mut pending) => {
            let op = if claim && !status {
                EnrollmentRetrievalOp::Claim
            } else {
                EnrollmentRetrievalOp::Status
            };
            let retrieval = enroll::build_retrieval(directory, &pending, op, "keyed", now())
                .map_err(io::Error::other)?;
            let response = enroll::exchange_wire_request(
                connection,
                &enroll::EnrollWireRequest::Retrieve(Box::new(retrieval)),
            )
            .await
            .map_err(io::Error::other)?;
            let output = match response {
                EnrollmentResponse::Status { .. } => {
                    enroll::apply_status_update(directory, &mut pending, &response)
                        .map_err(io::Error::other)?;
                    serde_json::json!({
                        "request_id": pending.request_id,
                        "compare_code": pending.compare_code,
                        "phase": pending.phase,
                        "response": response,
                    })
                }
                EnrollmentResponse::Handoff(handoff) => serde_json::json!({
                    "request_id": pending.request_id,
                    "role": handoff.role,
                    "token": handoff.offer.to_token()?,
                }),
                EnrollmentResponse::Submitted { .. } => {
                    serde_json::to_value(&response).map_err(io::Error::other)?
                }
            };
            orbist_trace::out!(
                "{}",
                serde_json::to_string(&output).map_err(io::Error::other)?
            );
        }
    }
    Ok(())
}

async fn run_enroll(args: EnrollArgs) -> Result<(), RunError> {
    orbist_trace::skip!("CLI wrapper whose enrollment completion is traced in finish_enroll");
    let EnrollArgs {
        state,
        home,
        pin,
        name,
        role,
        status,
        claim,
        clear,
    } = args;
    let directory = state::directory(state, "worker")?;
    if clear {
        enroll::clear(&directory)?;
        return Ok(());
    }
    let existing = enroll::load(&directory)?;
    let (home_addr, home_pin, device_name) = match existing.as_ref() {
        Some(pending) => (
            home.or_else(|| pending.home_addresses.first().copied())
                .ok_or_else(|| io::Error::other("missing --home address"))?,
            pin.unwrap_or_else(|| pending.home_fingerprint.clone()),
            name.unwrap_or_else(|| pending.device_name.clone()),
        ),
        None => (
            home.ok_or_else(|| io::Error::other("missing --home address"))?,
            pin.ok_or_else(|| io::Error::other("missing --pin home fingerprint"))?,
            name.unwrap_or_else(|| "worker".to_owned()),
        ),
    };
    enroll::plan_enrollment_routes(
        &home_pin,
        &[enroll::RouteCandidate::Direct { address: home_addr }],
    )
    .map_err(io::Error::other)?;
    let mut config =
        enroll::PrepareConfig::worker_default(device_name, home_pin.clone(), vec![home_addr]);
    config.requested_role = role;
    let key = remote::device_key(&directory)?;
    let own_pin = key.fingerprint()?;
    let home_identity = remote::keyed(&home_pin, "home");
    let roster = Roster::default();
    roster.trust(home_pin, home_identity.clone());
    let transport = KeyedTransport::bind(
        Direct,
        remote::keyed(&own_pin, &config.device_name),
        key,
        roster,
        SocketAddr::from(([127, 0, 0, 1], 0)),
    )
    .await?;
    let mut connection = match transport.connect(home_addr, &home_identity).await {
        Err(NetError::UnknownPeer(_) | NetError::IdentityMismatch { .. }) => {
            return Err(io::Error::other("home fingerprint mismatch; enrollment refused").into());
        }
        result => result?,
    };
    let prepared =
        enroll::prepare_or_resume(&directory, &config, now()).map_err(io::Error::other)?;
    finish_enroll(&directory, &mut connection, prepared, claim, status).await
}

fn open_coordinator_store(state: Option<PathBuf>) -> Result<Coordinator, RunError> {
    orbist_trace::skip!(
        "open_coordinator_store is a storage helper and its caller records the resulting transition"
    );
    let directory = state::directory(state, "coordinator")?;
    let pin = remote::fingerprint(&directory)?;
    let store = Store::open(&directory.join("orbist.redb"))?;
    let coordinator = Coordinator::restore(
        remote::keyed(&pin, "coordinator"),
        SocketAddr::from(([127, 0, 0, 1], 0)),
        store,
    )?;
    Ok(coordinator)
}

fn run_retire(action: RetireAction) -> Result<(), RunError> {
    orbist_trace::event!("retire.command");
    let output = match action {
        RetireAction::Preview { state, node } => {
            let home = open_coordinator_store(state)?;
            let preview = preview_retirement(&home, &NodeKey(node), &FleetProfile::default())
                .map_err(io::Error::other)?;
            serde_json::to_string(&preview).map_err(io::Error::other)?
        }
        RetireAction::Start {
            state,
            node,
            mode,
            wait_secs,
            dry_run,
            keep_trust,
            keep_machine,
        } => {
            let mut home = open_coordinator_store(state)?;
            let options = RetirementOptions {
                mode: match mode {
                    RetireModeArg::WaitForActiveRuns => RetirementMode::WaitForActiveRuns,
                    RetireModeArg::FailIfBusy => RetirementMode::FailIfBusy,
                    RetireModeArg::InterruptAndStop => RetirementMode::InterruptAndStop,
                },
                wait_timeout_secs: wait_secs,
                revoke_trust: !keep_trust,
                forget_machine: !keep_machine,
            };
            let record = retire_machine(
                &mut home,
                &NodeKey(node),
                options,
                &FleetProfile::default(),
                dry_run,
                now().0,
            )
            .map_err(io::Error::other)?;
            serde_json::to_string(&record).map_err(io::Error::other)?
        }
        RetireAction::Status { state, node } => {
            let home = open_coordinator_store(state)?;
            let status = retirement_status(&home, &NodeKey(node)).map_err(io::Error::other)?;
            serde_json::to_string(&status).map_err(io::Error::other)?
        }
        RetireAction::Abort { state, node } => {
            let mut home = open_coordinator_store(state)?;
            let record =
                abort_retirement(&mut home, &NodeKey(node), now().0).map_err(io::Error::other)?;
            serde_json::to_string(&record).map_err(io::Error::other)?
        }
        RetireAction::EmergencyRevoke {
            state,
            node,
            reason,
        } => {
            let mut home = open_coordinator_store(state)?;
            let receipt = emergency_revoke_machine(&mut home, &NodeKey(node), reason, now().0)
                .map_err(io::Error::other)?;
            serde_json::to_string(&receipt).map_err(io::Error::other)?
        }
    };
    orbist_trace::out!("{output}");
    Ok(())
}
