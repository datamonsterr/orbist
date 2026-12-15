use std::{
    collections::{BTreeMap, VecDeque},
    fs, io,
    io::Write as _,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_fleet::Coordinator;
use orbist_net::{
    ActiveRoute, Connection, DeviceKey, DialGate, Direct, KeyedTransport, LiveConnection,
    MAX_FRAME_BYTES, NetError, RaceConfig, RelayEndpoint, RelayListener, Roster, Route, RouteRacer,
    RouteTarget, SshTunnel, Stream, Transport,
};
use orbist_protocol::{
    Access, DesktopRequest, LocalReply, LocalRequest, LocalView, NodeKey, PeerIdentity, Role,
    TailnetId,
};
use orbist_remote::paths::{
    AuthState, CLOCK_JUMP_THRESHOLD, ConnectionState, Cursor, DIRECT_UPGRADE_INTERVAL,
    PeerRetryOwner, ProbeAction, SessionHealth, UPGRADE_JITTER, WakeAction, detect_clock_jump,
    order_direct_addresses,
};
use orbist_store::{Change, Record, Scope};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    sync::{Mutex as AsyncMutex, mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{
    local::{self, Call},
    phone,
    service::{Service, cloud::Caller},
};

const PORT: u16 = 47_625;
const LIMIT: usize = 16 << 20;
const DESKTOPS: &str = "remote/desktop/";
const SCHEME: &str = "orbist://home?v=1&";
const RETRY: Duration = Duration::from_secs(1);
const WAKE_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const MAX_DEDUP_ENTRIES: usize = 256;

fn jitter_sample() -> f64 {
    let mut bytes = [0_u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        return 0.5;
    }
    let bits = u64::from_le_bytes(bytes) >> 11;
    #[allow(clippy::cast_precision_loss)]
    let fraction = (bits as f64) / ((1_u64 << 53) as f64);
    fraction.clamp(0.0, 1.0)
}

type Allowed = Arc<RwLock<BTreeMap<String, Role>>>;
type DedupCache = Arc<Mutex<DedupStore>>;

#[derive(Default)]
struct DedupStore {
    entries: BTreeMap<(String, String), LocalReply>,
    order: VecDeque<(String, String)>,
}

impl DedupStore {
    fn get(&self, peer: &str, key: &str) -> Option<LocalReply> {
        self.entries
            .get(&(peer.to_owned(), key.to_owned()))
            .cloned()
    }

    fn insert(&mut self, peer: String, key: String, reply: LocalReply) {
        let id = (peer, key);
        if !self.entries.contains_key(&id) {
            if self.order.len() >= MAX_DEDUP_ENTRIES
                && let Some(oldest) = self.order.pop_front()
            {
                self.entries.remove(&oldest);
            }
            self.order.push_back(id.clone());
        }
        self.entries.insert(id, reply);
    }
}

const fn default_relay_enabled() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
struct Key {
    certificate: Vec<u8>,
    secret: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Desktop {
    role: Role,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ssh {
    pub server: SocketAddr,
    pub user: String,
    pub key: PathBuf,
    pub host_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RouteConfig {
    pub pin: String,
    pub addresses: Vec<SocketAddr>,
    pub ssh: Option<Ssh>,
    #[serde(default)]
    pub relays: Vec<RelayEndpoint>,
    #[serde(default = "default_relay_enabled")]
    pub relay_enabled: bool,
}

fn key_path(directory: &Path) -> PathBuf {
    directory.join("remote").join("key.json")
}

fn held_path(directory: &Path) -> PathBuf {
    directory.join("remote").join("held.json")
}

fn load_held(path: &Path) -> VecDeque<LocalRequest> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_held(path: &Path, queued: &VecDeque<LocalRequest>) -> io::Result<()> {
    if queued.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(queued)?;
    let mut options = fs::File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&tmp)?.write_all(&bytes)?;
    fs::rename(&tmp, path)
}

fn joined_path(directory: &Path) -> PathBuf {
    directory.join("remote.json")
}

fn create_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

pub(crate) fn device_key(directory: &Path) -> io::Result<DeviceKey> {
    let path = key_path(directory);
    fs::create_dir_all(directory.join("remote"))?;
    if !path.exists() {
        let made = DeviceKey::generate().map_err(io::Error::other)?;
        let held = Key {
            certificate: made.certificate().to_vec(),
            secret: made.secret().to_vec(),
        };
        match create_private(&path, &serde_json::to_vec(&held)?) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
    }
    let held: Key = serde_json::from_slice(&fs::read(path)?)?;
    Ok(DeviceKey::from_der(held.certificate, held.secret))
}

pub(crate) fn fingerprint(directory: &Path) -> io::Result<String> {
    device_key(directory)?
        .fingerprint()
        .map_err(io::Error::other)
}

fn parse_link(link: &str) -> io::Result<(String, Vec<SocketAddr>)> {
    let parts = link
        .trim()
        .strip_prefix(SCHEME)
        .ok_or_else(|| io::Error::other("this is not a home link"))?;
    let mut pin = None;
    let mut addresses = Vec::new();
    for part in parts.split('&') {
        match part.split_once('=') {
            Some(("pin", value)) if !value.is_empty() => pin = Some(value.to_owned()),
            Some(("addr", value)) => addresses.push(value.parse().map_err(io::Error::other)?),
            _ => return Err(io::Error::other("the home link is damaged")),
        }
    }
    let pin = pin.ok_or_else(|| io::Error::other("the home link has no key"))?;
    if addresses.is_empty() {
        return Err(io::Error::other("the home link has no address"));
    }
    Ok((pin, order_direct_addresses(&addresses)))
}

pub(crate) fn join(directory: &Path, link: &str, ssh: Option<Ssh>) -> io::Result<()> {
    join_with_routes(directory, link, ssh, Vec::new(), true)
}

pub(crate) fn join_with_routes(
    directory: &Path,
    link: &str,
    ssh: Option<Ssh>,
    relays: Vec<RelayEndpoint>,
    relay_enabled: bool,
) -> io::Result<()> {
    let (pin, addresses) = parse_link(link)?;
    let joined = RouteConfig {
        pin,
        addresses,
        ssh,
        relays,
        relay_enabled,
    };
    fs::create_dir_all(directory)?;
    fs::write(joined_path(directory), serde_json::to_vec(&joined)?)
}

pub(crate) fn saved_routes(directory: &Path) -> io::Result<RouteConfig> {
    let mut config: RouteConfig = serde_json::from_slice(&fs::read(joined_path(directory))?)?;
    config.addresses = order_direct_addresses(&config.addresses);
    Ok(config)
}

pub(crate) fn configure_routes(
    directory: &Path,
    ssh: Option<Ssh>,
    relays: Vec<RelayEndpoint>,
    relay_enabled: bool,
) -> io::Result<()> {
    let mut config = saved_routes(directory)?;
    config.ssh = ssh;
    config.relays = relays;
    config.relay_enabled = relay_enabled;
    fs::write(joined_path(directory), serde_json::to_vec(&config)?)
}

pub(crate) fn set_relay_enabled(directory: &Path, enabled: bool) -> io::Result<()> {
    let mut config = saved_routes(directory)?;
    config.relay_enabled = enabled;
    fs::write(joined_path(directory), serde_json::to_vec(&config)?)
}

pub(crate) fn joined(directory: &Path) -> bool {
    joined_path(directory).exists()
}

pub(crate) fn leave(directory: &Path) -> io::Result<()> {
    match fs::remove_file(joined_path(directory)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

pub(crate) fn keyed(fingerprint: &str, name: &str) -> PeerIdentity {
    PeerIdentity {
        node_key: NodeKey(fingerprint.to_owned()),
        tailnet_id: TailnetId("keyed".to_owned()),
        device_name: name.to_owned(),
    }
}

async fn send<T: Serialize + Sync>(
    connection: &mut impl Connection,
    message: &T,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(message)?;
    let mut parts = bytes.chunks(MAX_FRAME_BYTES - 1).peekable();
    while let Some(part) = parts.next() {
        let mut frame = vec![u8::from(parts.peek().is_some())];
        frame.extend_from_slice(part);
        connection.send(frame).await.map_err(io::Error::other)?;
    }
    Ok(())
}

async fn receive<T: DeserializeOwned>(connection: &mut impl Connection) -> io::Result<T> {
    let mut bytes = Vec::new();
    loop {
        let frame = connection.receive().await.map_err(io::Error::other)?;
        let (more, part) = frame
            .split_first()
            .ok_or_else(|| io::Error::other("an empty frame"))?;
        bytes.extend_from_slice(part);
        if bytes.len() > LIMIT {
            return Err(io::Error::other("the message is too large"));
        }
        if *more == 0 {
            return Ok(serde_json::from_slice(&bytes)?);
        }
    }
}

fn allowed(role: Role, request: &LocalRequest) -> bool {
    match request {
        request if request.is_cloud() => crate::service::cloud::permits(role, request),
        LocalRequest::Keyed { request, .. } => allowed(role, request),
        LocalRequest::View | LocalRequest::Watch | LocalRequest::Records { .. } => true,
        LocalRequest::Shutdown
        | LocalRequest::RequerySystem1 { .. }
        | LocalRequest::System1Hook { .. }
        | LocalRequest::Tool { .. }
        | LocalRequest::Tools { .. }
        | LocalRequest::RequestDesktop { .. }
        | LocalRequest::DecideDesktop { .. }
        | LocalRequest::AllowDesktop { .. }
        | LocalRequest::ForgetDesktop { .. } => false,
        _ => role.access() == Access::Work,
    }
}

#[derive(Clone)]
pub(crate) struct Desktops {
    roster: Roster,
    roles: Allowed,
    pin: String,
    addresses: Vec<SocketAddr>,
    transport: Arc<KeyedTransport<Direct>>,
    calls: mpsc::Sender<Call>,
    views: watch::Receiver<LocalView>,
    dedup: DedupCache,
}

fn pending(fingerprint: &str) -> String {
    format!("remote/request/{fingerprint}")
}

fn remove_request(fingerprint: &str) -> Change {
    Change::Delete {
        scope: Scope::Engine,
        key: pending(fingerprint),
    }
}

fn role_of(roles: &Allowed, fingerprint: &str) -> Option<Role> {
    roles
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(fingerprint)
        .copied()
}

impl Desktops {
    fn trust(&self, fingerprint: &str, role: Role) {
        self.roles
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(fingerprint.to_owned(), role);
        self.roster
            .trust(fingerprint.to_owned(), keyed(fingerprint, "desktop"));
    }

    pub(crate) fn local_address(&self) -> SocketAddr {
        self.transport.local_address()
    }

    pub(crate) fn pin(&self) -> &str {
        &self.pin
    }

    pub(crate) fn attach_relay(&self, endpoint: RelayEndpoint) -> JoinHandle<()> {
        let transport = Arc::clone(&self.transport);
        let roles = Arc::clone(&self.roles);
        let calls = self.calls.clone();
        let views = self.views.clone();
        let dedup = Arc::clone(&self.dedup);
        let listener = RelayListener::new(endpoint, self.pin.clone());
        tokio::spawn(async move {
            loop {
                match listener.accept_stream().await {
                    Ok((stream, address)) => {
                        let transport = Arc::clone(&transport);
                        let roles = Arc::clone(&roles);
                        let calls = calls.clone();
                        let views = views.clone();
                        let dedup = Arc::clone(&dedup);
                        tokio::spawn(async move {
                            match transport.accept_stream(stream, address).await {
                                Ok(connection) => {
                                    serve(connection, roles, calls, views, dedup).await;
                                }
                                Err(error) => eprintln!("remote relay: {error}"),
                            }
                        });
                    }
                    Err(NetError::RelayDisabled) => return,
                    Err(NetError::TimedOut) => {}
                    Err(error) => {
                        eprintln!("remote relay: {error}");
                        tokio::time::sleep(RETRY).await;
                    }
                }
            }
        })
    }

    pub(crate) fn request(
        &self,
        home: &mut Coordinator,
        fingerprint: String,
        role: Role,
    ) -> Result<String, String> {
        if !URL_SAFE_NO_PAD
            .decode(&fingerprint)
            .is_ok_and(|key| key.len() == 32)
        {
            return Err("invalid desktop fingerprint".to_owned());
        }
        if role_of(&self.roles, &fingerprint).is_some() {
            return Err("this desktop already has access".to_owned());
        }
        let link = self.link()?;
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|error| error.to_string())?;
        let change = Change::Put(Record {
            scope: Scope::Engine,
            key: pending(&fingerprint),
            updated_at: phone::now(),
            value: serde_json::to_value(DesktopRequest {
                id: URL_SAFE_NO_PAD.encode(nonce),
                fingerprint,
                role,
            })
            .map_err(|error| error.to_string())?,
        });
        phone::commit(home, &[change])?;
        Ok(link)
    }

    pub(crate) fn decide(
        &self,
        home: &mut Coordinator,
        request: &DesktopRequest,
        allow: bool,
    ) -> Result<(), String> {
        let key = pending(&request.fingerprint);
        let records = home
            .records(Scope::Engine)
            .map_err(|error| error.to_string())?;
        let current = records
            .into_iter()
            .find(|record| record.key == key)
            .and_then(|record| serde_json::from_value::<DesktopRequest>(record.value).ok());
        if current.as_ref() != Some(request) {
            return Err("this desktop request has changed".to_owned());
        }
        if allow {
            self.allow(home, &request.fingerprint, request.role)
                .map(drop)
        } else {
            phone::commit(home, &[remove_request(&request.fingerprint)])
        }
    }

    pub(crate) fn allow(
        &self,
        home: &mut Coordinator,
        fingerprint: &str,
        role: Role,
    ) -> Result<String, String> {
        let link = self.link()?;
        let change = Change::Put(Record {
            scope: Scope::Engine,
            key: format!("{DESKTOPS}{fingerprint}"),
            updated_at: phone::now(),
            value: serde_json::to_value(Desktop { role }).map_err(|error| error.to_string())?,
        });
        phone::commit(home, &[change, remove_request(fingerprint)])?;
        self.trust(fingerprint, role);
        Ok(link)
    }

    fn link(&self) -> Result<String, String> {
        if self.addresses.is_empty() {
            return Err("this computer has no address another can reach".to_owned());
        }
        let mut link = format!("{SCHEME}pin={}", self.pin());
        link.extend(
            self.addresses
                .iter()
                .map(|address| format!("&addr={address}")),
        );
        Ok(link)
    }

    pub(crate) fn forget(&self, home: &mut Coordinator, fingerprint: &str) -> Result<(), String> {
        let change = Change::Delete {
            scope: Scope::Engine,
            key: format!("{DESKTOPS}{fingerprint}"),
        };
        phone::commit(home, &[change, remove_request(fingerprint)])?;
        self.roles
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(fingerprint);
        self.roster.forget(fingerprint);
        Ok(())
    }
}

fn saved(home: &Coordinator) -> Vec<(String, Role)> {
    let records = home.records(Scope::Engine).unwrap_or_else(|error| {
        eprintln!("remote: cannot read the allowed desktops: {error}");
        Vec::new()
    });
    records
        .into_iter()
        .filter_map(|record| {
            let fingerprint = record.key.strip_prefix(DESKTOPS)?.to_owned();
            let desktop: Desktop = serde_json::from_value(record.value).ok()?;
            Some((fingerprint, desktop.role))
        })
        .collect()
}

pub(crate) struct Gate {
    pub listen: Option<SocketAddr>,
    pub tailnet: IpAddr,
    pub relays: Vec<RelayEndpoint>,
}

impl Gate {
    fn wanted(&self, home: &Coordinator) -> bool {
        self.listen.is_some()
            || home.records(Scope::Engine).is_ok_and(|records| {
                records.iter().any(|record| {
                    record.key.starts_with("remote/request/") || record.key.starts_with(DESKTOPS)
                })
            })
    }

    pub(crate) async fn reach(
        &self,
        directory: &Path,
        home: &Coordinator,
        calls: &mpsc::Sender<Call>,
        service: &mut Service,
        request: Option<&LocalRequest>,
    ) -> io::Result<()> {
        let needed = match request {
            Some(request) => matches!(
                request,
                LocalRequest::AllowDesktop { .. }
                    | LocalRequest::RequestDesktop { .. }
                    | LocalRequest::DecideDesktop { .. }
            ),
            None => self.wanted(home),
        };
        if needed && !service.reaches_desktops() {
            let calls = calls.clone();
            let opened = self.open(directory, home, calls, service.views()).await?;
            service.open_desktops(opened);
        }
        Ok(())
    }

    async fn open(
        &self,
        directory: &Path,
        home: &Coordinator,
        calls: mpsc::Sender<Call>,
        views: watch::Receiver<LocalView>,
    ) -> io::Result<Desktops> {
        let listen = self
            .listen
            .unwrap_or_else(|| SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)));
        let key = device_key(directory)?;
        let pin = key.fingerprint().map_err(io::Error::other)?;
        let roster = Roster::default();
        let identity = keyed(&pin, "home");
        let transport = Arc::new(
            KeyedTransport::bind(Direct, identity, key, roster.clone(), listen)
                .await
                .map_err(io::Error::other)?,
        );
        let dedup = DedupCache::default();
        let desktops = Desktops {
            roster,
            roles: Allowed::default(),
            pin,
            addresses: order_direct_addresses(&phone::advertised(
                transport.local_address(),
                self.tailnet,
                phone::interfaces(),
            )),
            transport: Arc::clone(&transport),
            calls: calls.clone(),
            views: views.clone(),
            dedup: Arc::clone(&dedup),
        };
        for (fingerprint, role) in saved(home) {
            desktops.trust(&fingerprint, role);
        }
        for endpoint in self.relays.iter().filter(|endpoint| endpoint.enabled) {
            let _relay_task = desktops.attach_relay(endpoint.clone());
        }
        println!("desktops {}", desktops.local_address());
        let roles = Arc::clone(&desktops.roles);
        tokio::spawn(async move {
            loop {
                match transport.accept().await {
                    Ok(connection) => {
                        tokio::spawn(serve(
                            connection,
                            Arc::clone(&roles),
                            calls.clone(),
                            views.clone(),
                            Arc::clone(&dedup),
                        ));
                    }
                    Err(NetError::Io(error)) => {
                        eprintln!("remote: {error}");
                        tokio::time::sleep(RETRY).await;
                    }
                    Err(error) => eprintln!("remote: {error}"),
                }
            }
        });
        Ok(desktops)
    }
}

async fn serve(
    mut connection: impl Connection,
    roles: Allowed,
    calls: mpsc::Sender<Call>,
    mut views: watch::Receiver<LocalView>,
    dedup: DedupCache,
) {
    let fingerprint = connection.peer().node_key.0.clone();
    loop {
        let Ok(request) = receive::<LocalRequest>(&mut connection).await else {
            return;
        };
        let Some(role) = role_of(&roles, &fingerprint) else {
            return;
        };
        if !allowed(role, &request) {
            let refused = LocalReply::Refused {
                reason: "this device may not do that".to_owned(),
            };
            if send(&mut connection, &refused).await.is_err() {
                return;
            }
            continue;
        }
        if request == LocalRequest::Watch {
            while role_of(&roles, &fingerprint).is_some() {
                let mut snapshot = views.borrow_and_update().clone();
                snapshot.cloud = None;
                let view = LocalReply::View(Box::new(snapshot));
                if send(&mut connection, &view).await.is_err() || views.changed().await.is_err() {
                    break;
                }
            }
            return;
        }
        let idempotency_key = match &request {
            LocalRequest::Keyed { key, .. } => Some(key.clone()),
            _ => None,
        };
        if let Some(key) = &idempotency_key {
            let cached = dedup
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&fingerprint, key);
            if let Some(reply) = cached {
                if send(&mut connection, &reply).await.is_err() {
                    return;
                }
                continue;
            }
        }
        let (reply, answered) = oneshot::channel();
        if calls
            .send((request, reply, Caller::remote(&fingerprint, role)))
            .await
            .is_err()
        {
            return;
        }
        let Ok(mut reply) = answered.await else {
            return;
        };
        if let LocalReply::View(view) = &mut reply {
            view.cloud = None;
        }
        if let Some(key) = idempotency_key {
            dedup.lock().unwrap_or_else(PoisonError::into_inner).insert(
                fingerprint.clone(),
                key,
                reply.clone(),
            );
        }
        if send(&mut connection, &reply).await.is_err() {
            return;
        }
    }
}

pub(crate) struct Way(Option<SshTunnel>);

impl Way {
    pub(crate) fn new(ssh: Option<Ssh>) -> io::Result<Self> {
        Ok(Self(ssh.map(tunnel).transpose()?))
    }
}

impl Route for Way {
    async fn open(&self, address: SocketAddr) -> Result<Stream, NetError> {
        match &self.0 {
            Some(tunnel) => tunnel.open(address).await,
            None => Direct.open(address).await,
        }
    }
}

fn tunnel(ssh: Ssh) -> io::Result<SshTunnel> {
    let key = russh::keys::load_secret_key(&ssh.key, None).map_err(io::Error::other)?;
    Ok(SshTunnel::new(ssh.server, &ssh.user, key, ssh.host_key))
}

fn target_from_config(config: &RouteConfig) -> io::Result<RouteTarget> {
    let mut target = RouteTarget::new(order_direct_addresses(&config.addresses))
        .with_relays(config.relays.clone(), config.relay_enabled);
    if let Some(ssh) = &config.ssh {
        let ssh_target = config.addresses.first().copied().unwrap_or(ssh.server);
        target = target.with_ssh(ssh_target, Arc::new(tunnel(ssh.clone())?));
    }
    Ok(target)
}

fn needs_idempotency_key(request: &LocalRequest) -> bool {
    !matches!(
        request,
        LocalRequest::Keyed { .. }
            | LocalRequest::View
            | LocalRequest::Watch
            | LocalRequest::Records { .. }
            | LocalRequest::Shutdown
    )
}

pub(crate) struct RemoteClient {
    transport: Arc<KeyedTransport<Way>>,
    home: PeerIdentity,
    target: RwLock<RouteTarget>,
    racer: RouteRacer,
    line: AsyncMutex<Option<LiveConnection>>,
    health: watch::Sender<SessionHealth>,
    held: Mutex<VecDeque<LocalRequest>>,
    held_path: Option<PathBuf>,
    last_cursor: Mutex<(Cursor, Option<LocalView>)>,
    next_key: AtomicU64,
    epoch: u64,
}

impl RemoteClient {
    pub(crate) async fn open(directory: &Path, config: RaceConfig) -> io::Result<Self> {
        let routes = saved_routes(directory)?;
        let key = device_key(directory)?;
        let own = key.fingerprint().map_err(io::Error::other)?;
        let roster = Roster::default();
        let home = keyed(&routes.pin, "home");
        roster.trust(routes.pin.clone(), home.clone());
        let way = Way::new(routes.ssh.clone())?;
        let local_only = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let transport = Arc::new(
            KeyedTransport::bind(way, keyed(&own, "desktop"), key, roster, local_only)
                .await
                .map_err(io::Error::other)?,
        );
        let target = target_from_config(&routes)?;
        Ok(Self::connect_with(transport, home, target, config)
            .with_held_store(held_path(directory)))
    }

    pub(crate) fn connect_with(
        transport: Arc<KeyedTransport<Way>>,
        home: PeerIdentity,
        target: RouteTarget,
        config: RaceConfig,
    ) -> Self {
        let config_ready = !target.direct_addresses.is_empty()
            || target.ssh.is_some()
            || (target.relay_enabled && target.relays.iter().any(|r| r.enabled));
        let (health, _) = watch::channel(SessionHealth::disconnected(config_ready, None));
        let epoch = now_ms().max(1);
        Self {
            transport,
            home,
            target: RwLock::new(target),
            racer: RouteRacer::new(config, DialGate::default()),
            line: AsyncMutex::new(None),
            health,
            held: Mutex::new(VecDeque::new()),
            held_path: None,
            last_cursor: Mutex::new((Cursor { epoch, seq: 0 }, None)),
            next_key: AtomicU64::new(1),
            epoch,
        }
    }

    pub(crate) fn with_held_store(mut self, path: PathBuf) -> Self {
        let existing = load_held(&path);
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = existing;
        self.held_path = Some(path);
        self
    }

    fn persist_held(&self, queue: &VecDeque<LocalRequest>) {
        if let Some(path) = &self.held_path
            && let Err(error) = save_held(path, queue)
        {
            eprintln!("remote: cannot save queued commands: {error}");
        }
    }

    pub(crate) fn health(&self) -> watch::Receiver<SessionHealth> {
        self.health.subscribe()
    }

    pub(crate) fn update_target(&self, target: RouteTarget) {
        let config_ready = !target.direct_addresses.is_empty()
            || target.ssh.is_some()
            || (target.relay_enabled && target.relays.iter().any(|r| r.enabled));
        *self.target.write().unwrap_or_else(PoisonError::into_inner) = target;
        self.health.send_modify(|state| {
            state.config_ready = config_ready;
        });
    }

    pub(crate) fn held_count(&self) -> usize {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub(crate) async fn active_route(&self) -> Option<ActiveRoute> {
        self.line
            .lock()
            .await
            .as_ref()
            .map(|live| live.route.clone())
    }

    fn current_target(&self) -> RouteTarget {
        self.target
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn wrap_idempotent(&self, request: LocalRequest) -> LocalRequest {
        if needs_idempotency_key(&request) {
            let seq = self.next_key.fetch_add(1, Ordering::Relaxed);
            request.keyed(format!("remote-{}-{seq}", self.epoch))
        } else {
            request
        }
    }

    fn mark_connected(&self, route: &ActiveRoute) {
        self.health.send_modify(|state| {
            state.connection = ConnectionState::Connected;
            state.authentication = AuthState::Authenticated;
            state.active_route = Some(route.descriptor());
            state.last_contact_ms = Some(now_ms());
            state.stale = false;
            state.failure_reason = None;
        });
    }

    fn mark_failed(&self, error: &NetError, held: bool) {
        self.health.send_modify(|state| {
            state.connection = if held {
                ConnectionState::Held
            } else {
                ConnectionState::Reconnecting
            };
            if matches!(
                error,
                NetError::IdentityMismatch { .. }
                    | NetError::ForeignTailnet { .. }
                    | NetError::UnknownPeer(_)
            ) {
                state.authentication = AuthState::Refused;
            }
            state.active_route = None;
            state.failure_reason = Some(error.to_string());
        });
    }

    async fn dial(&self) -> Result<LiveConnection, NetError> {
        let target = self.current_target();
        match self
            .racer
            .connect(&self.transport, &self.home, &target)
            .await
        {
            Ok(live) => {
                self.mark_connected(&live.route);
                Ok(live)
            }
            Err(error) => {
                self.mark_failed(&error, matches!(error, NetError::RelayDisabled));
                Err(error)
            }
        }
    }

    pub(crate) async fn ask(&self, request: LocalRequest) -> Result<LocalReply, NetError> {
        let prepared = self.wrap_idempotent(request);
        let mut guard = self.line.lock().await;
        for attempt in 0..2 {
            let live = match guard.as_mut() {
                Some(live) => live,
                None => guard.insert(self.dial().await?),
            };
            let exchange = async {
                send(&mut live.connection, &prepared)
                    .await
                    .map_err(NetError::Io)?;
                receive::<LocalReply>(&mut live.connection)
                    .await
                    .map_err(NetError::Io)
            }
            .await;
            match exchange {
                Ok(reply) => {
                    self.mark_connected(&live.route);
                    return Ok(reply);
                }
                Err(error) => {
                    *guard = None;
                    if attempt == 1 {
                        self.mark_failed(&error, false);
                        return Err(error);
                    }
                }
            }
        }
        Err(NetError::Closed)
    }

    pub(crate) async fn ask_or_hold(
        &self,
        request: LocalRequest,
    ) -> Result<Option<LocalReply>, NetError> {
        let queueable =
            needs_idempotency_key(&request) || matches!(request, LocalRequest::Keyed { .. });
        let prepared = self.wrap_idempotent(request);
        match self.ask(prepared.clone()).await {
            Ok(reply) => Ok(Some(reply)),
            Err(NetError::RelayDisabled) if queueable => {
                let mut guard = self.held.lock().unwrap_or_else(PoisonError::into_inner);
                guard.push_back(prepared);
                self.persist_held(&guard);
                drop(guard);
                self.mark_failed(&NetError::RelayDisabled, true);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) async fn flush_held(&self) -> Result<Vec<LocalReply>, NetError> {
        let mut replies = Vec::new();
        loop {
            let next = self
                .held
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .front()
                .cloned();
            let Some(request) = next else {
                return Ok(replies);
            };
            let reply = self.ask(request).await?;
            let mut guard = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            guard.pop_front();
            self.persist_held(&guard);
            drop(guard);
            replies.push(reply);
        }
    }

    pub(crate) async fn probe_active_path(&self, probe_timeout: Duration) -> bool {
        let mut guard = self.line.lock().await;
        let Some(live) = guard.as_mut() else {
            return false;
        };
        let probe = async {
            send(&mut live.connection, &LocalRequest::View)
                .await
                .map_err(NetError::Io)?;
            match receive::<LocalReply>(&mut live.connection)
                .await
                .map_err(NetError::Io)?
            {
                LocalReply::View(_) => Ok(()),
                _ => Err(NetError::Closed),
            }
        };
        match tokio::time::timeout(probe_timeout, probe).await {
            Ok(Ok(())) => {
                self.mark_connected(&live.route);
                true
            }
            _ => {
                *guard = None;
                false
            }
        }
    }

    pub(crate) async fn try_upgrade_command_line(&self) -> Option<ActiveRoute> {
        let current = {
            let guard = self.line.lock().await;
            guard.as_ref()?.route.clone()
        };
        if current.is_direct() {
            return None;
        }
        let target = self.current_target();
        let upgraded = self
            .racer
            .probe_upgrade(&self.transport, &self.home, &current, &target)
            .await?;
        let route = upgraded.route.clone();
        *self.line.lock().await = Some(upgraded);
        self.mark_connected(&route);
        Some(route)
    }

    pub(crate) async fn subscribe(self: &Arc<Self>) -> Result<RemoteSubscription, NetError> {
        let mut live = self.dial().await?;
        send(&mut live.connection, &LocalRequest::Watch)
            .await
            .map_err(NetError::Io)?;
        let (cursor, last_view) = self
            .last_cursor
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Ok(RemoteSubscription {
            client: Arc::clone(self),
            live,
            last_view,
            cursor,
        })
    }

    fn record_cursor(&self, cursor: Cursor, view: &LocalView) {
        let mut guard = self
            .last_cursor
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.0 = cursor;
        guard.1 = Some(view.clone());
    }
}

pub(crate) struct RemoteSubscription {
    client: Arc<RemoteClient>,
    live: LiveConnection,
    last_view: Option<LocalView>,
    cursor: Cursor,
}

impl RemoteSubscription {
    pub(crate) fn active_route(&self) -> &ActiveRoute {
        &self.live.route
    }

    pub(crate) const fn confirmed_cursor(&self) -> Cursor {
        self.cursor
    }

    pub(crate) async fn next_view(&mut self) -> Result<LocalView, NetError> {
        loop {
            match receive::<LocalReply>(&mut self.live.connection)
                .await
                .map_err(NetError::Io)?
            {
                LocalReply::View(view) => {
                    let view = *view;
                    if self.last_view.as_ref() == Some(&view) {
                        continue;
                    }
                    self.cursor.seq += 1;
                    self.last_view = Some(view.clone());
                    self.client.record_cursor(self.cursor, &view);
                    self.client.health.send_modify(|state| {
                        state.last_contact_ms = Some(now_ms());
                        state.stale = false;
                        state.confirmed_cursor = Some((self.cursor.epoch, self.cursor.seq));
                    });
                    return Ok(view);
                }
                LocalReply::Refused { reason } => {
                    return Err(NetError::Relay(reason));
                }
                _ => {}
            }
        }
    }

    pub(crate) async fn upgrade_while_delivering(
        &mut self,
        delivered: &mut Vec<LocalView>,
    ) -> Option<ActiveRoute> {
        if self.live.route.is_direct() {
            return None;
        }
        let target = self.client.current_target();
        let current = self.live.route.clone();
        let probe = async {
            let mut candidate = self
                .client
                .racer
                .probe_upgrade(&self.client.transport, &self.client.home, &current, &target)
                .await?;
            if send(&mut candidate.connection, &LocalRequest::Watch)
                .await
                .is_err()
            {
                return None;
            }
            match receive::<LocalReply>(&mut candidate.connection).await {
                Ok(LocalReply::View(view)) => Some((candidate, *view)),
                _ => None,
            }
        };
        tokio::pin!(probe);
        let mut live_open = true;
        loop {
            tokio::select! {
                result = &mut probe => {
                    let (candidate, initial_view) = result?;
                    let route = candidate.route.clone();
                    self.live = candidate;
                    self.client.mark_connected(&route);
                    if self.last_view.as_ref() != Some(&initial_view) {
                        self.cursor.seq += 1;
                        self.last_view = Some(initial_view.clone());
                        self.client.record_cursor(self.cursor, &initial_view);
                        self.client.health.send_modify(|state| {
                            state.confirmed_cursor = Some((self.cursor.epoch, self.cursor.seq));
                        });
                        delivered.push(initial_view);
                    }
                    return Some(route);
                }
                incoming = receive::<LocalReply>(&mut self.live.connection), if live_open => {
                    match incoming {
                        Ok(LocalReply::View(view)) => {
                            let view = *view;
                            if self.last_view.as_ref() != Some(&view) {
                                self.cursor.seq += 1;
                                self.last_view = Some(view.clone());
                                self.client.record_cursor(self.cursor, &view);
                                self.client.health.send_modify(|state| {
                                    state.last_contact_ms = Some(now_ms());
                                    state.stale = false;
                                    state.confirmed_cursor = Some((self.cursor.epoch, self.cursor.seq));
                                });
                                delivered.push(view);
                            }
                        }
                        Ok(_) => {}
                        Err(_) => {
                            live_open = false;
                        }
                    }
                }
            }
        }
    }
}

fn spawn_watch_loop(
    watching: Arc<RemoteClient>,
    routes_dir: PathBuf,
    views: watch::Sender<LocalView>,
) {
    tokio::spawn(async move {
        let mut retry_owner = PeerRetryOwner::new();
        loop {
            if let Ok(routes) = saved_routes(&routes_dir)
                && let Ok(target) = target_from_config(&routes)
            {
                watching.update_target(target);
            }
            let wait = match watching.subscribe().await {
                Ok(mut subscription) => {
                    let connected_at = now_ms();
                    retry_owner.on_connected(connected_at);
                    let mut last_wall_ms = connected_at;
                    let mut last_mono = tokio::time::Instant::now();
                    if watching.held_count() > 0 {
                        watching.flush_held().await.ok();
                    }
                    let upgrade_jitter =
                        Duration::from_secs_f64(UPGRADE_JITTER.as_secs_f64() * jitter_sample());
                    let mut next_upgrade =
                        tokio::time::Instant::now() + DIRECT_UPGRADE_INTERVAL + upgrade_jitter;
                    let mut next_wake_check = last_mono + WAKE_CHECK_INTERVAL;
                    let mut replace_immediately = false;
                    loop {
                        let relayed = subscription.active_route().is_relayed();
                        tokio::select! {
                            incoming = subscription.next_view() => {
                                match incoming {
                                    Ok(view) => {
                                        views.send_replace(view);
                                    }
                                    Err(error) => {
                                        let cursor = subscription.confirmed_cursor();
                                        eprintln!(
                                            "remote: {error} (cursor {}:{})",
                                            cursor.epoch, cursor.seq
                                        );
                                        break;
                                    }
                                }
                            }
                            () = tokio::time::sleep_until(next_upgrade), if relayed => {
                                let upgrade_jitter = Duration::from_secs_f64(
                                    UPGRADE_JITTER.as_secs_f64() * jitter_sample(),
                                );
                                next_upgrade = tokio::time::Instant::now()
                                    + DIRECT_UPGRADE_INTERVAL
                                    + upgrade_jitter;
                                let mut caught = Vec::new();
                                if subscription.upgrade_while_delivering(&mut caught).await.is_some() {
                                    watching.try_upgrade_command_line().await;
                                }
                                for view in caught {
                                    views.send_replace(view);
                                }
                            }
                            () = tokio::time::sleep_until(next_wake_check) => {
                                let current_wall_ms = now_ms();
                                let elapsed_mono = last_mono.elapsed();
                                let wake = detect_clock_jump(
                                    last_wall_ms,
                                    current_wall_ms,
                                    elapsed_mono,
                                    CLOCK_JUMP_THRESHOLD,
                                );
                                last_wall_ms = current_wall_ms;
                                last_mono = tokio::time::Instant::now();
                                next_wake_check = last_mono + WAKE_CHECK_INTERVAL;
                                if let Some(reason) = wake
                                    && let WakeAction::ProbePath { timeout } = retry_owner
                                        .on_wake(reason, subscription.active_route().is_direct())
                                {
                                    let healthy = watching.probe_active_path(timeout).await;
                                    if retry_owner.on_probe_result(now_ms(), healthy)
                                        == ProbeAction::ReplacePath
                                    {
                                        replace_immediately = true;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    if replace_immediately {
                        Duration::ZERO
                    } else {
                        retry_owner.on_disconnected(now_ms(), jitter_sample()).delay
                    }
                }
                Err(error) => {
                    eprintln!("remote: {error}");
                    retry_owner.on_dial_failure(jitter_sample()).delay
                }
            };
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
    });
}

pub(crate) async fn proxy(directory: &Path) -> io::Result<()> {
    let remote = Arc::new(RemoteClient::open(directory, RaceConfig::default()).await?);
    let health = remote.health();
    let first = remote.ask(LocalRequest::View).await;
    let LocalReply::View(view) = first.map_err(|error| {
        io::Error::other(format!("the home did not accept this computer: {error}"))
    })?
    else {
        return Err(io::Error::other("the home sent no view"));
    };
    if remote.held_count() > 0 {
        remote.flush_held().await.ok();
    }
    let (views, latest) = watch::channel(*view);
    let mut calls = local::listen(directory, latest)?.1;
    spawn_watch_loop(Arc::clone(&remote), directory.to_path_buf(), views);
    println!("listening {}", directory.display());
    while let Some((request, reply, _)) = calls.recv().await {
        if request == LocalRequest::Shutdown {
            reply.send(LocalReply::Done).ok();
            tokio::time::sleep(Duration::from_millis(100)).await;
            break;
        }
        if let Ok(routes) = saved_routes(directory)
            && let Ok(target) = target_from_config(&routes)
        {
            remote.update_target(target);
        }
        match remote.ask_or_hold(request).await {
            Ok(Some(answer)) => {
                reply.send(answer).ok();
            }
            Ok(None) => {
                let held = remote.held_count();
                let route_state = health.borrow().connection;
                let active = remote.active_route().await.map(|route| route.class);
                reply
                    .send(LocalReply::Refused {
                        reason: format!(
                            "relay is disabled ({route_state:?}, route {active:?}); {held} command(s) queued until a route is available"
                        ),
                    })
                    .ok();
            }
            Err(error) => {
                eprintln!("remote: {error}");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbist_domain::projects::NavigationTarget;
    use orbist_net::{RelayServer, RelayTap, RouteRacer};
    use orbist_protocol::{MachineView, fleet::View as FleetView};
    use orbist_remote::paths::RouteClass;

    fn test_view(marker: &str) -> LocalView {
        LocalView {
            fleet: FleetView::default(),
            cloud: None,
            selected: NavigationTarget::Global,
            mates: Vec::new(),
            cards: Vec::new(),
            notices: Vec::new(),
            runs: Vec::new(),
            approvals: Vec::new(),
            turns: Vec::new(),
            decisions: Vec::new(),
            logins: Vec::new(),
            machines: vec![MachineView {
                name: marker.to_owned(),
                drivers: Vec::new(),
            }],
        }
    }

    fn view_marker(view: &LocalView) -> Option<&str> {
        view.machines.first().map(|machine| machine.name.as_str())
    }

    #[test]
    fn saved_routes_preserve_legacy_remote_json_and_persist_relays() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let legacy = serde_json::json!({
            "pin": "test-pin",
            "addresses": ["100.90.10.2:47625", "192.168.1.5:47625"],
            "ssh": null
        });
        fs::write(joined_path(dir.path()), serde_json::to_vec(&legacy)?)?;
        let loaded = saved_routes(dir.path())?;
        assert_eq!(loaded.pin, "test-pin");
        assert_eq!(loaded.relays, [] as [RelayEndpoint; 0]);
        assert!(loaded.relay_enabled);
        assert_eq!(
            loaded.addresses,
            vec![
                SocketAddr::from(([192, 168, 1, 5], 47625)),
                SocketAddr::from(([100, 90, 10, 2], 47625)),
            ]
        );
        let relay = RelayEndpoint {
            address: SocketAddr::from(([127, 0, 0, 1], 48000)),
            token: "tok-1".to_owned(),
            primary: true,
            enabled: true,
        };
        configure_routes(dir.path(), None, vec![relay.clone()], true)?;
        let updated = saved_routes(dir.path())?;
        assert_eq!(updated.relays, vec![relay]);
        assert!(updated.relay_enabled);
        set_relay_enabled(dir.path(), false)?;
        let disabled = saved_routes(dir.path())?;
        assert!(!disabled.relay_enabled);
        Ok(())
    }

    struct RelayTestHarness {
        direct_addr: SocketAddr,
        _relay_server: RelayServer,
        relay_endpoint: RelayEndpoint,
        relay_tap: RelayTap,
        relay_token: String,
        home_identity: PeerIdentity,
        client_transport: Arc<KeyedTransport<Way>>,
        views_tx: watch::Sender<LocalView>,
        executed: Arc<AtomicU64>,
        tasks: Vec<JoinHandle<()>>,
    }

    impl Drop for RelayTestHarness {
        fn drop(&mut self) {
            for task in &self.tasks {
                task.abort();
            }
        }
    }

    fn spawn_test_service(
        mut calls_rx: mpsc::Receiver<Call>,
        views_driver: watch::Sender<LocalView>,
        executed_count: Arc<AtomicU64>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            while let Some((request, reply, _caller)) = calls_rx.recv().await {
                match request {
                    LocalRequest::View => {
                        reply
                            .send(LocalReply::View(Box::new(views_driver.borrow().clone())))
                            .ok();
                    }
                    LocalRequest::Keyed { request, .. } => {
                        if let LocalRequest::AddProject { goal, .. } = *request {
                            let count = executed_count.fetch_add(1, Ordering::SeqCst) + 1;
                            views_driver.send_modify(|v| {
                                *v = test_view(&format!("goal:{goal}:{count}"));
                            });
                        }
                        reply.send(LocalReply::Done).ok();
                    }
                    _ => {
                        reply.send(LocalReply::Done).ok();
                    }
                }
            }
        })
    }

    async fn setup_relay_harness() -> Result<RelayTestHarness, Box<dyn std::error::Error>> {
        let home_key = DeviceKey::generate()?;
        let client_key = DeviceKey::generate()?;
        let home_pin = home_key.fingerprint()?;
        let client_pin = client_key.fingerprint()?;
        let home_identity = keyed(&home_pin, "home");
        let client_identity = keyed(&client_pin, "desktop");
        let home_roster = Roster::default();
        home_roster.trust(client_pin.clone(), client_identity.clone());
        let client_roster = Roster::default();
        client_roster.trust(home_pin.clone(), home_identity.clone());

        let home_transport = Arc::new(
            KeyedTransport::bind(
                Direct,
                home_identity.clone(),
                home_key,
                home_roster.clone(),
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            )
            .await?,
        );
        let direct_addr = home_transport.local_address();

        let relay_tap = RelayTap::default();
        let relay_token = "valid-relay-token".to_owned();
        let relay_server = RelayServer::bind_observed(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            [(home_pin.clone(), relay_token.clone())],
            relay_tap.clone(),
        )
        .await?;
        let relay_endpoint = RelayEndpoint {
            address: relay_server.local_address(),
            token: relay_token.clone(),
            primary: true,
            enabled: true,
        };

        let roles: Allowed = Arc::new(RwLock::new(BTreeMap::from([(client_pin, Role::Worker)])));
        let (calls_tx, calls_rx) = mpsc::channel::<Call>(32);
        let (views_tx, views_rx) = watch::channel(test_view("v1"));
        let dedup = DedupCache::default();
        let executed = Arc::new(AtomicU64::new(0));
        let service_task = spawn_test_service(calls_rx, views_tx.clone(), Arc::clone(&executed));

        let desktops = Desktops {
            roster: home_roster,
            roles: Arc::clone(&roles),
            pin: home_pin,
            addresses: vec![direct_addr],
            transport: Arc::clone(&home_transport),
            calls: calls_tx.clone(),
            views: views_rx.clone(),
            dedup: Arc::clone(&dedup),
        };
        let direct_accept = tokio::spawn(async move {
            while let Ok(conn) = home_transport.accept().await {
                tokio::spawn(serve(
                    conn,
                    Arc::clone(&roles),
                    calls_tx.clone(),
                    views_rx.clone(),
                    Arc::clone(&dedup),
                ));
            }
        });
        let relay_accept = desktops.attach_relay(relay_endpoint.clone());

        let client_transport = Arc::new(
            KeyedTransport::bind(
                Way::new(None)?,
                client_identity,
                client_key,
                client_roster,
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            )
            .await?,
        );
        Ok(RelayTestHarness {
            direct_addr,
            _relay_server: relay_server,
            relay_endpoint,
            relay_tap,
            relay_token,
            home_identity,
            client_transport,
            views_tx,
            executed,
            tasks: vec![relay_accept, direct_accept, service_task],
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn live_commands_fallback_upgrade_and_dedup_over_real_relay_and_direct()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = setup_relay_harness().await?;
        let fast_config = RaceConfig {
            direct_head_start: Duration::from_millis(20),
            primary_head_start: Duration::from_millis(20),
            fallback_head_start: Duration::from_millis(40),
            open_timeout: Duration::from_secs(3),
            upgrade_timeout: Duration::from_secs(2),
        };
        let unreachable_port =
            std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?
                .local_addr()?;
        let relay_only_target = RouteTarget::new(vec![unreachable_port])
            .with_relays(vec![harness.relay_endpoint.clone()], true);

        let held_dir = tempfile::tempdir()?;
        let held_file = held_path(held_dir.path());
        let client = Arc::new(
            RemoteClient::connect_with(
                Arc::clone(&harness.client_transport),
                harness.home_identity.clone(),
                relay_only_target,
                fast_config,
            )
            .with_held_store(held_file.clone()),
        );

        let secret_marker = "confidential-secret-command-marker-998877";
        let add_cmd = LocalRequest::AddProject {
            folder: "/tmp/work".to_owned(),
            goal: secret_marker.to_owned(),
        };
        let keyed_cmd = add_cmd.keyed("cmd-once-1".to_owned());
        assert_eq!(client.ask(keyed_cmd.clone()).await?, LocalReply::Done);
        assert_eq!(client.ask(keyed_cmd).await?, LocalReply::Done);
        assert_eq!(harness.executed.load(Ordering::SeqCst), 1);
        assert_eq!(
            client.active_route().await.map(|r| r.class),
            Some(RouteClass::PrimaryRelay)
        );
        assert!(!harness.relay_tap.is_empty());
        assert!(!harness.relay_tap.contains_slice(secret_marker.as_bytes()));
        assert!(
            !harness
                .relay_tap
                .contains_slice(harness.relay_token.as_bytes())
        );

        let mut sub = client.subscribe().await?;
        assert_eq!(sub.active_route().class, RouteClass::PrimaryRelay);
        let v1 = sub.next_view().await?;
        assert_eq!(
            view_marker(&v1),
            Some(format!("goal:{secret_marker}:1").as_str())
        );

        client.update_target(
            RouteTarget::new(vec![harness.direct_addr])
                .with_relays(vec![harness.relay_endpoint.clone()], true),
        );
        harness.views_tx.send_modify(|v| {
            *v = test_view("during-upgrade-v2");
        });
        let mut during = Vec::new();
        let upgraded = sub.upgrade_while_delivering(&mut during).await;
        assert_eq!(upgraded.map(|r| r.class), Some(RouteClass::DirectLan));
        assert_eq!(sub.active_route().class, RouteClass::DirectLan);
        assert_eq!(
            during
                .iter()
                .filter(|v| view_marker(v) == Some("during-upgrade-v2"))
                .count(),
            1
        );

        let cmd_upgraded = client.try_upgrade_command_line().await;
        assert_eq!(cmd_upgraded.map(|r| r.class), Some(RouteClass::DirectLan));
        assert!(client.probe_active_path(Duration::from_secs(2)).await);

        client.update_target(
            RouteTarget::new(vec![unreachable_port])
                .with_relays(vec![harness.relay_endpoint.clone()], false),
        );
        *client.line.lock().await = None;
        assert!(!client.probe_active_path(Duration::from_secs(1)).await);
        let held_reply = client
            .ask_or_hold(LocalRequest::AddProject {
                folder: "/tmp/held".to_owned(),
                goal: "queued-while-relay-disabled".to_owned(),
            })
            .await?;
        assert_eq!(held_reply, None);
        assert_eq!(client.held_count(), 1);
        assert_eq!(client.health().borrow().connection, ConnectionState::Held);

        let restarted = RemoteClient::connect_with(
            Arc::clone(&harness.client_transport),
            harness.home_identity.clone(),
            RouteTarget::new(vec![harness.direct_addr]),
            fast_config,
        )
        .with_held_store(held_file);
        assert_eq!(restarted.held_count(), 1);
        let flushed = restarted.flush_held().await?;
        assert_eq!(flushed, vec![LocalReply::Done]);
        assert_eq!(restarted.held_count(), 0);
        assert_eq!(harness.executed.load(Ordering::SeqCst), 2);

        drop(RouteRacer::default());
        drop(harness);
        Ok(())
    }
}

#[test]
fn remote_roles_cannot_inherit_local_cloud_authority() {
    let view = orbist_protocol::cloud::CloudView::default();
    let restore = LocalRequest::ConfirmRestore(orbist_protocol::cloud::Change::new(
        &view,
        orbist_protocol::cloud::Id::default(),
    ));
    let migrate = LocalRequest::ResumeMove(orbist_protocol::cloud::Change::new(
        &view,
        orbist_protocol::cloud::Id::default(),
    ));
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in [&restore, &migrate] {
            assert!(!allowed(role, request));
            assert!(!allowed(role, &request.clone().keyed("nested".into())));
        }
        let status = LocalRequest::CloudStatus(orbist_protocol::cloud::Id::default());
        assert_eq!(allowed(role, &status), role.access() == Access::Work);
        assert!(allowed(
            role,
            &LocalRequest::DeviceHealth(orbist_protocol::cloud::Id::default())
        ));
    }
}
