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
use orbist_engine::setup::inherited::Shared;
use orbist_fleet::Coordinator;
use orbist_net::{
    ActiveRoute, Connection, DeviceKey, DialGate, Direct, FramedConnection, KeyedTransport,
    LiveConnection, MAX_FRAME_BYTES, NetError, RaceConfig, RelayEndpoint, RelayListener, Roster,
    Route, RouteRacer, RouteTarget, SshTunnel, Stream, Transport,
};
use orbist_protocol::{
    Access, DesktopRequest, LocalReply, LocalRequest, LocalView, NodeKey, PeerIdentity, Role,
    TailnetId,
};
use orbist_remote::paths::{
    AuthState, CLOCK_JUMP_THRESHOLD, ConnectionState, Cursor, DIRECT_UPGRADE_INTERVAL,
    PeerRetryOwner, ProbeAction, ProbeOutcome, RetryDecision, SessionHealth, UPGRADE_JITTER,
    UPGRADE_TIMEOUT, WakeAction, WakeReason, detect_clock_jump, jitter_sample,
    order_direct_addresses,
};
use orbist_store::{Change, Record, Scope};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncWrite, WriteHalf},
    sync::{Mutex as AsyncMutex, mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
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
const CONFIG_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const LEGACY_PROBE_DELAY: Duration = Duration::from_secs(1);
const FRAMES_IN_FLIGHT: usize = 4;
const MAX_DEDUP_ENTRIES: usize = 256;

type Allowed = Arc<RwLock<BTreeMap<String, Role>>>;
type DedupCache = Arc<Mutex<DedupStore>>;

#[derive(Default)]
struct DedupStore {
    entries: BTreeMap<(String, String), LocalReply>,
    order: VecDeque<(String, String)>,
}

impl DedupStore {
    fn get(&self, peer: &str, key: &str) -> Option<LocalReply> {
        orbist_trace::skip!(
            "DedupStore::get is a storage helper and its caller records the resulting transition"
        );
        self.entries
            .get(&(peer.to_owned(), key.to_owned()))
            .cloned()
    }

    fn insert(&mut self, peer: String, key: String, reply: LocalReply) {
        orbist_trace::skip!(
            "DedupStore::insert is a storage helper and its caller records the resulting transition"
        );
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
    orbist_trace::skip!(
        "default_relay_enabled is a pure read over its arguments and records nothing"
    );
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
    orbist_trace::skip!("held_path is a pure read over its arguments and records nothing");
    directory.join("remote").join("held.json")
}

fn load_held(path: &Path) -> VecDeque<LocalRequest> {
    orbist_trace::skip!(
        "load_held is a storage helper and its caller records the resulting transition"
    );
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_held(path: &Path, queued: &VecDeque<LocalRequest>) -> io::Result<()> {
    orbist_trace::skip!(
        "save_held is a storage helper and its caller records the resulting transition"
    );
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

pub(crate) fn joined_path(directory: &Path) -> PathBuf {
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
    orbist_trace::skip!("now_ms is a pure read over its arguments and records nothing");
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
    orbist_trace::skip!(
        "parse_link is a pure decision or conversion and the caller records the outcome"
    );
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
    orbist_trace::skip!("Join exchange carrying pairing secrets, so it is not recorded");
    join_with_routes(directory, link, ssh, Vec::new(), true)
}

pub(crate) fn join_with_routes(
    directory: &Path,
    link: &str,
    ssh: Option<Ssh>,
    relays: Vec<RelayEndpoint>,
    relay_enabled: bool,
) -> io::Result<()> {
    orbist_trace::skip!("Join exchange carrying pairing secrets, so it is not recorded");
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
    orbist_trace::skip!(
        "saved_routes is a storage helper and its caller records the resulting transition"
    );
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
    orbist_trace::skip!(
        "configure_routes is a pure decision or conversion and the caller records the outcome"
    );
    let mut config = saved_routes(directory)?;
    config.ssh = ssh;
    config.relays = relays;
    config.relay_enabled = relay_enabled;
    fs::write(joined_path(directory), serde_json::to_vec(&config)?)
}

pub(crate) fn set_relay_enabled(directory: &Path, enabled: bool) -> io::Result<()> {
    orbist_trace::event!("remote.relay_toggled", "enabled": enabled);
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
    connection: &mut FramedConnection<impl AsyncWrite + Unpin>,
    message: &T,
) -> io::Result<()> {
    orbist_trace::skip!("Raw frame write whose payload must stay out of the trace");
    let bytes = serde_json::to_vec(message)?;
    if bytes.len() > LIMIT {
        return Err(io::Error::other("the message is too large"));
    }
    let mut parts = bytes.chunks(MAX_FRAME_BYTES - 1).peekable();
    while let Some(part) = parts.next() {
        let mut frame = vec![u8::from(parts.peek().is_some())];
        frame.extend_from_slice(part);
        connection
            .send_frame(&frame)
            .await
            .map_err(io::Error::other)?;
    }
    Ok(())
}

async fn receive<T: DeserializeOwned>(
    connection: &mut FramedConnection<impl AsyncRead + Unpin>,
) -> io::Result<T> {
    orbist_trace::skip!("Deserialize only inside the authenticated desktop connection");
    Ok(serde_json::from_slice(&receive_bytes(connection).await?)?)
}

async fn receive_bytes(
    connection: &mut FramedConnection<impl AsyncRead + Unpin>,
) -> io::Result<Vec<u8>> {
    orbist_trace::skip!("Raw frame read whose payload must stay out of the trace");
    let mut bytes = Vec::new();
    loop {
        let frame = connection.receive_frame().await.map_err(io::Error::other)?;
        let (more, part) = frame
            .split_first()
            .ok_or_else(|| io::Error::other("an empty frame"))?;
        bytes.extend_from_slice(part);
        if bytes.len() > LIMIT {
            return Err(io::Error::other("the message is too large"));
        }
        if *more == 0 {
            return Ok(bytes);
        }
    }
}

fn local_context_request(request: &LocalRequest) -> bool {
    orbist_trace::skip!("Pure classification of local workspace and knowledge operations");
    matches!(
        request,
        LocalRequest::CreateWorkspace { .. }
            | LocalRequest::SwitchWorkspace { .. }
            | LocalRequest::AddRepository { .. }
            | LocalRequest::RemoveRepository { .. }
            | LocalRequest::MoveRepository { .. }
            | LocalRequest::SelectRepository { .. }
            | LocalRequest::RunGit { .. }
            | LocalRequest::SaveKnowledge { .. }
            | LocalRequest::RemoveKnowledge { .. }
            | LocalRequest::EnableKnowledgeCollection { .. }
            | LocalRequest::NoteKnowledgeUsed { .. }
            | LocalRequest::ShareArtifact { .. }
            | LocalRequest::OpenArtifact { .. }
            | LocalRequest::SetSpecLocation { .. }
            | LocalRequest::PublishSpec { .. }
            | LocalRequest::SaveInstructions { .. }
            | LocalRequest::CheckDrift { .. }
            | LocalRequest::NoteCorrection { .. }
            | LocalRequest::NoteFailure { .. }
            | LocalRequest::ApproveSuggestion { .. }
            | LocalRequest::DismissSuggestion { .. }
            | LocalRequest::UndoPreference { .. }
            | LocalRequest::PromotePreference { .. }
            | LocalRequest::RecordEvidence { .. }
    )
}

fn local_fleet_request(request: &LocalRequest) -> bool {
    orbist_trace::skip!("Pure permission check for local fleet settings and home imports");
    matches!(
        request,
        LocalRequest::CorrectInventory { .. }
            | LocalRequest::SetInventoryPush { .. }
            | LocalRequest::AuthorizeDevice { .. }
            | LocalRequest::CancelPairing { .. }
            | LocalRequest::RevokePairing { .. }
            | LocalRequest::EditMachineSetting { .. }
            | LocalRequest::ResolveSettingConflict { .. }
            | LocalRequest::SetStandaloneHomes { .. }
            | LocalRequest::PreviewImportHome { .. }
            | LocalRequest::ImportHome { .. }
            | LocalRequest::MachinePolicy { .. }
            | LocalRequest::SetRunLimits { .. }
            | LocalRequest::SetRoutingMode { .. }
            | LocalRequest::ChangeAccount { .. }
            | LocalRequest::SetProviderMode { .. }
    )
}

fn allowed(role: Role, request: &LocalRequest) -> bool {
    orbist_trace::skip!("Pure permission check; the remote session records refusals");
    match request {
        request if local_fleet_request(request) => false,
        LocalRequest::StartHomeMove { .. }
        | LocalRequest::CancelHomeMove { .. }
        | LocalRequest::RetryHomeMove { .. }
        | LocalRequest::ManualTakeover { .. }
        | LocalRequest::PlannedTakeover { .. }
        | LocalRequest::AppointStandby { .. }
        | LocalRequest::AppointWitness { .. }
        | LocalRequest::SetPhoneApprover { .. }
        | LocalRequest::SetNetworkMode(_)
        | LocalRequest::RequestKitExport(_)
        | LocalRequest::ExportAccountKit(_)
        | LocalRequest::RetireAccountKit(_)
        | LocalRequest::RollbackMove(_)
        | LocalRequest::CleanupSource(_)
        | LocalRequest::UpgradeService(_)
        | LocalRequest::UnlockWorkspace(_) => false,
        request if request.is_cloud() => crate::service::cloud::permits(role, request),
        LocalRequest::Keyed { request, .. } => {
            !matches!(
                request.as_ref(),
                LocalRequest::StartAccountSignIn { .. } | LocalRequest::CancelAccountSignIn { .. }
            ) && allowed(role, request)
        }
        LocalRequest::StartAccountSignIn {
            provider,
            device: true,
        } => {
            role.access() == Access::Work
                && matches!(provider.as_str(), "claude" | "codex" | "antigravity")
        }
        LocalRequest::CancelAccountSignIn { session } => {
            role.access() == Access::Work
                && session
                    .split_once(":sign-in-")
                    .is_some_and(|(peer, number)| {
                        peer.starts_with("desktop-") && number.parse::<u64>().is_ok()
                    })
        }
        _ => allowed_workspace_request(role, request),
    }
}

fn allowed_workspace_request(role: Role, request: &LocalRequest) -> bool {
    orbist_trace::skip!("The remote session records refused workspace requests");
    match request {
        LocalRequest::DeviceConfig { .. } => role.access() == Access::Work,
        LocalRequest::SetDeviceSetting { key, value, .. } => {
            role.access() == Access::Work && key.choices().contains(value)
        }
        LocalRequest::View | LocalRequest::Watch | LocalRequest::Records { .. } => true,
        LocalRequest::EditRule { .. }
        | LocalRequest::RemoveRule { .. }
        | LocalRequest::Shutdown
        | LocalRequest::ShutdownIfIdle { .. }
        | LocalRequest::ReadPermissions
        | LocalRequest::RevokeAlways { .. }
        | LocalRequest::Approve {
            lifetime: orbist_protocol::local::ApprovalLifetime::AlwaysV1,
            ..
        }
        | LocalRequest::RequerySystem1 { .. }
        | LocalRequest::System1Hook { .. }
        | LocalRequest::Tool { .. }
        | LocalRequest::Tools { .. }
        | LocalRequest::RequestDesktop { .. }
        | LocalRequest::DecideDesktop { .. }
        | LocalRequest::AllowDesktop { .. }
        | LocalRequest::ForgetDesktop { .. }
        | LocalRequest::ContextUsage
        | LocalRequest::DecideRoute { .. }
        | LocalRequest::RefreshQuota
        | LocalRequest::StoreCredential { .. }
        | LocalRequest::PiKey { .. }
        | LocalRequest::CustomEndpoint { .. }
        | LocalRequest::CheckSecret { .. }
        | LocalRequest::RemoveSecret { .. }
        | LocalRequest::SaveSecret { .. }
        | LocalRequest::StartAccountSignIn { .. }
        | LocalRequest::Browser { .. }
        | LocalRequest::AccountSignInCode { .. }
        | LocalRequest::ConfigureAccount { .. }
        | LocalRequest::ConfigureIntegration { .. }
        | LocalRequest::CheckIntegration { .. }
        | LocalRequest::SetIntegrationPolicy { .. }
        | LocalRequest::InvokeIntegration { .. }
        | LocalRequest::EnableIntegration { .. }
        | LocalRequest::EnableAction { .. }
        | LocalRequest::RemoveIntegration { .. }
        | LocalRequest::AdmitSharedRun { .. }
        | LocalRequest::StartForgeSignIn { .. }
        | LocalRequest::CancelForgeSignIn { .. }
        | LocalRequest::Deliver { .. }
        | LocalRequest::EditProject {
            edit:
                orbist_protocol::ProjectEdit::Grant(..)
                | orbist_protocol::ProjectEdit::AskBeforeTools(..)
                | orbist_protocol::ProjectEdit::Cap(..)
                | orbist_protocol::ProjectEdit::CostLimit(..)
                | orbist_protocol::ProjectEdit::Rigor(..)
                | orbist_protocol::ProjectEdit::Delivery(..)
                | orbist_protocol::ProjectEdit::Autonomy(..),
            ..
        }
        | LocalRequest::DisconnectForge { .. }
        | LocalRequest::ConfigureMediaProvider { .. }
        | LocalRequest::WithdrawMediaProvider { .. }
        | LocalRequest::InvokeMediaProvider { .. }
        | LocalRequest::ExpireSession { .. }
        | LocalRequest::TeachLesson { .. }
        | LocalRequest::RecallLessons { .. }
        | LocalRequest::SaveRunbook { .. }
        | LocalRequest::AllowCommands { .. }
        | LocalRequest::WithdrawCommands { .. }
        | LocalRequest::RunCommand { .. }
        | LocalRequest::CommandRecord { .. }
        | LocalRequest::ApplySetting { .. }
        | LocalRequest::DeviceSignIn { .. }
        | LocalRequest::AppliedSettings
        | LocalRequest::StartHeavy { .. }
        | LocalRequest::HeavyStatus
        | LocalRequest::StopHeavy
        | LocalRequest::PinTask { .. }
        | LocalRequest::CloseTask { .. }
        | LocalRequest::RetainTasks { .. }
        | LocalRequest::ExportHistory
        | LocalRequest::SetCopyRetention { .. }
        | LocalRequest::ExportData { .. }
        | LocalRequest::PreviewRetain { .. }
        | LocalRequest::ConfirmRetain { .. }
        | LocalRequest::ResetData { .. }
        | LocalRequest::CheckProcess { .. }
        | LocalRequest::SetHeavyConfig { .. }
        | LocalRequest::RunHeavy { .. }
        | LocalRequest::ServiceReport
        | LocalRequest::RunServiceAction { .. }
        | LocalRequest::PinNote { .. }
        | LocalRequest::UnpinNote { .. }
        | LocalRequest::ApproveAlways { .. }
        | LocalRequest::StartFreeze { .. }
        | LocalRequest::StopFreeze
        | LocalRequest::ExportCorpus { .. } => false,
        _ => role.access() == Access::Work && !local_context_request(request),
    }
}

pub(crate) fn for_peer(view: &mut LocalView, caller: &Caller) {
    orbist_trace::skip!("Pure view redaction on every remote view");
    view.cloud = None;
    view.sign_ins.retain_mut(|login| {
        if !login
            .session
            .starts_with(&format!("{}:sign-in-", caller.name))
        {
            return false;
        }
        login.recovery.clear();
        login.install.clear();
        login.detail.clear();
        login.needs_code = false;
        true
    });
    view.forge_sign_ins.clear();
    view.forge = None;
    for mate in &mut view.mates {
        mate.private_instructions.clear();
    }
}

#[derive(Clone)]
pub(crate) struct Desktops {
    directory: Arc<Path>,
    roster: Roster,
    roles: Allowed,
    pin: String,
    addresses: Vec<SocketAddr>,
    transport: Arc<KeyedTransport<Direct>>,
    calls: mpsc::Sender<Call>,
    views: watch::Receiver<LocalView>,
    dedup: DedupCache,
    network: crate::service::cloud::NetworkGate,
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
        orbist_trace::skip!("Reads the local address for display");
        self.transport.local_address()
    }

    pub(crate) fn pin(&self) -> &str {
        orbist_trace::skip!(
            "Stores a desktop identity pin; the pinned value is a credential-like fingerprint"
        );
        &self.pin
    }

    pub(crate) fn attach_relay(&self, endpoint: RelayEndpoint) -> JoinHandle<()> {
        orbist_trace::event!("remote.relay_attached");
        let directory = Arc::clone(&self.directory);
        let transport = Arc::clone(&self.transport);
        let roles = Arc::clone(&self.roles);
        let calls = self.calls.clone();
        let views = self.views.clone();
        let dedup = Arc::clone(&self.dedup);
        let mut network = self.network.subscribe();
        let mut watch_network = true;
        let listener = RelayListener::new(endpoint, self.pin.clone());
        tokio::spawn(async move {
            loop {
                if !network.borrow().allows_network() {
                    orbist_trace::event!("network.blocked", "surface": "relay", "mode": "offline");
                    if network.changed().await.is_err() {
                        return;
                    }
                    continue;
                }
                let accepted = if watch_network {
                    tokio::select! {
                        changed = network.changed() => {
                            if changed.is_err() {
                                watch_network = false;
                            }
                            continue;
                        }
                        result = listener.accept_stream() => result,
                    }
                } else {
                    listener.accept_stream().await
                };
                match accepted {
                    Ok((stream, address)) => {
                        let directory = Arc::clone(&directory);
                        let transport = Arc::clone(&transport);
                        let roles = Arc::clone(&roles);
                        let calls = calls.clone();
                        let views = views.clone();
                        let dedup = Arc::clone(&dedup);
                        tokio::spawn(async move {
                            match transport.accept_stream(stream, address).await {
                                Ok(connection) => {
                                    desktop_session(
                                        connection, roles, calls, views, dedup, directory,
                                    )
                                    .await;
                                }
                                Err(error) => orbist_trace::err!("remote relay: {error}"),
                            }
                        });
                    }
                    Err(NetError::RelayDisabled) => return,
                    Err(NetError::TimedOut) => {}
                    Err(error) => {
                        orbist_trace::err!("remote relay: {error}");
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
        orbist_trace::skip!("Builds a link record for a desktop from saved routes");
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
        orbist_trace::skip!("forget_saved records the durable revocation");
        forget_saved(home, fingerprint)?;
        self.roles
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(fingerprint);
        self.roster.forget(fingerprint);
        Ok(())
    }
}

pub(crate) fn can_steer(home: &Coordinator, caller: &Caller) -> bool {
    orbist_trace::skip!(
        "Recheck the authenticated desktop grant at commit time without recording pins"
    );
    *caller == Caller::owner()
        || saved(home).into_iter().any(|(pin, role)| {
            role.access() == Access::Work && Caller::remote(&pin, role) == *caller
        })
}

pub(crate) fn forget_saved(home: &mut Coordinator, fingerprint: &str) -> Result<(), String> {
    let change = Change::Delete {
        scope: Scope::Engine,
        key: format!("{DESKTOPS}{fingerprint}"),
    };
    phone::commit(home, &[change, remove_request(fingerprint)])?;
    orbist_trace::event!("desktop.grant_revoked");
    Ok(())
}

fn saved(home: &Coordinator) -> Vec<(String, Role)> {
    orbist_trace::skip!("The remote worker records the saved connection");
    let records = home.records(Scope::Engine).unwrap_or_else(|error| {
        orbist_trace::err!("remote: cannot read the allowed desktops: {error}");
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
    pub network: crate::service::cloud::NetworkGate,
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
                .map_err(|error| {
                    io::Error::other(crate::run::listening(error, "--remote-listen"))
                })?,
        );
        let dedup = DedupCache::default();
        let desktops = Desktops {
            directory: Arc::from(directory),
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
            network: self.network.clone(),
        };
        for (fingerprint, role) in saved(home) {
            desktops.trust(&fingerprint, role);
        }
        for endpoint in self.relays.iter().filter(|endpoint| endpoint.enabled) {
            let _relay_task = desktops.attach_relay(endpoint.clone());
        }
        orbist_trace::event!("desktop.listening", "loopback": self.tailnet.is_loopback());
        orbist_trace::out!("desktops {}", desktops.local_address());
        let directory = Arc::clone(&desktops.directory);
        let roles = Arc::clone(&desktops.roles);
        tokio::spawn(async move {
            loop {
                match transport.accept().await {
                    Ok(connection) => {
                        tokio::spawn(desktop_session(
                            connection,
                            Arc::clone(&roles),
                            calls.clone(),
                            views.clone(),
                            Arc::clone(&dedup),
                            Arc::clone(&directory),
                        ));
                    }
                    Err(NetError::Io(error)) => {
                        orbist_trace::err!("remote: {error}");
                        tokio::time::sleep(RETRY).await;
                    }
                    Err(error) => orbist_trace::err!("remote: {error}"),
                }
            }
        });
        Ok(desktops)
    }
}

#[derive(Serialize, Deserialize)]
struct WatchPing {
    ping: u64,
}

impl WatchPing {
    fn heartbeat(&self) -> LocalReply {
        orbist_trace::skip!("Frequent heartbeat tick");
        LocalReply::Output(serde_json::json!({ "heartbeat": self.ping }))
    }
}

async fn watch_view(
    views: &mut watch::Receiver<LocalView>,
    calls: &mpsc::Sender<Call>,
    caller: &Caller,
) -> io::Result<LocalReply> {
    orbist_trace::skip!("Builds one watch view for the stream on every update");
    let mut snapshot = views.borrow_and_update().clone();
    local::confirm_output(calls, snapshot.fleet.authority, caller.clone()).await?;
    for_peer(&mut snapshot, caller);
    Ok(LocalReply::View(Box::new(snapshot)))
}

async fn serve_watch(
    connection: FramedConnection<Stream>,
    roles: &Allowed,
    fingerprint: &str,
    mut views: watch::Receiver<LocalView>,
    calls: &mpsc::Sender<Call>,
    caller: &Caller,
) -> io::Result<()> {
    orbist_trace::skip!("Serves watch views per connection; each view is routine traffic");
    let _present = crate::peers::remote();
    let (mut input, mut output) = connection.into_split();
    send(&mut output, &watch_view(&mut views, calls, caller).await?).await?;
    loop {
        let ping = receive::<WatchPing>(&mut input);
        tokio::pin!(ping);
        loop {
            let reply = tokio::select! {
                biased;
                request = &mut ping => request?.heartbeat(),
                changed = views.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                    watch_view(&mut views, calls, caller).await?
                }
            };
            if role_of(roles, fingerprint).is_none() {
                return Ok(());
            }
            send(&mut output, &reply).await?;
            if matches!(reply, LocalReply::Output(_)) {
                break;
            }
        }
    }
}

async fn desktop_session(
    connection: FramedConnection<Stream>,
    roles: Allowed,
    calls: mpsc::Sender<Call>,
    views: watch::Receiver<LocalView>,
    dedup: DedupCache,
    directory: Arc<Path>,
) {
    orbist_trace::event!("desktop.connected");
    serve(connection, roles, calls, views, dedup, directory).await;
    orbist_trace::event!("desktop.disconnected");
}

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize, Deserialize)]
enum SnapshotRequest {
    #[serde(rename = "orbist.home.v2")]
    Pull,
}

async fn share_snapshot(
    connection: &mut FramedConnection<Stream>,
    roles: &Allowed,
    directory: Arc<Path>,
    fingerprint: &str,
) -> io::Result<()> {
    orbist_trace::skip!("Sharing grants and configuration contents must remain private");
    let permitted =
        || role_of(roles, fingerprint).is_some_and(|role| role.access() == Access::Work);
    let mut snapshot = None;
    if permitted() {
        let peer = fingerprint.to_owned();
        snapshot = tokio::task::spawn_blocking(move || {
            orbist_engine::setup::inherited::shared(&directory, &peer).ok()
        })
        .await
        .map_err(io::Error::other)?;
        if !permitted() {
            snapshot = None;
        }
    }
    send(connection, &snapshot).await
}

pub(crate) async fn pull_home(directory: &Path) -> io::Result<(String, Shared)> {
    orbist_trace::event!("home.sync_requested");
    tokio::time::timeout(SNAPSHOT_TIMEOUT, async {
        RemoteClient::open(directory, RaceConfig::default())
            .await?
            .pull_snapshot()
            .await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "home sync timed out"))?
}

async fn serve(
    mut connection: FramedConnection<Stream>,
    roles: Allowed,
    calls: mpsc::Sender<Call>,
    views: watch::Receiver<LocalView>,
    dedup: DedupCache,
    directory: Arc<Path>,
) {
    let fingerprint = connection.peer().node_key.0.clone();
    loop {
        let Ok(payload) = receive_bytes(&mut connection).await else {
            return;
        };
        let Some(role) = role_of(&roles, &fingerprint) else {
            return;
        };
        let request = match serde_json::from_slice::<LocalRequest>(&payload) {
            Ok(request) => request,
            Err(_) if serde_json::from_slice::<SnapshotRequest>(&payload).is_ok() => {
                if role_of(&roles, &fingerprint).is_none() {
                    orbist_trace::event!("home.sync_refused", "reason": "no role");
                    return;
                }
                let sent = tokio::time::timeout(
                    SNAPSHOT_TIMEOUT,
                    share_snapshot(&mut connection, &roles, directory, &fingerprint),
                )
                .await;
                orbist_trace::event!("home.sync_replied", "ok": matches!(sent, Ok(Ok(()))));
                return;
            }
            Err(_) => return,
        };
        drop(payload);
        if !allowed(role, &request)
            || matches!(&request, LocalRequest::CancelAccountSignIn { session } if !session.starts_with(&format!("{}:sign-in-", Caller::remote(&fingerprint, role).name)))
        {
            orbist_trace::event!("desktop.refused", "role": role);
            let refused = LocalReply::Refused {
                reason: "this device may not do that".to_owned(),
            };
            if send(&mut connection, &refused).await.is_err() {
                return;
            }
            continue;
        }
        let caller = Caller::remote(&fingerprint, role);
        if request == LocalRequest::Watch {
            serve_watch(connection, &roles, &fingerprint, views, &calls, &caller)
                .await
                .ok();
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
                let term = views.borrow().fleet.authority;
                if local::confirm_output(&calls, term, caller).await.is_err() {
                    return;
                }
                if send(&mut connection, &reply).await.is_err() {
                    return;
                }
                continue;
            }
        }
        let (reply, answered) = oneshot::channel();
        let call = (request, reply, caller, None);
        let Some(mut reply) = local::dispatch(&calls, call, answered).await else {
            return;
        };
        if let LocalReply::View(view) = &mut reply {
            for_peer(view, &Caller::remote(&fingerprint, role));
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
    orbist_trace::skip!(
        "target_from_config is a pure decision or conversion and the caller records the outcome"
    );
    let mut target = RouteTarget::new(order_direct_addresses(&config.addresses))
        .with_relays(config.relays.clone(), config.relay_enabled);
    if let Some(ssh) = &config.ssh {
        let ssh_target = config.addresses.first().copied().unwrap_or(ssh.server);
        target = target.with_ssh(ssh_target, Arc::new(tunnel(ssh.clone())?));
    }
    Ok(target)
}

fn needs_idempotency_key(request: &LocalRequest) -> bool {
    orbist_trace::skip!(
        "needs_idempotency_key is a pure read over its arguments and records nothing"
    );
    !matches!(
        request,
        LocalRequest::Keyed { .. }
            | LocalRequest::View
            | LocalRequest::Watch
            | LocalRequest::Records { .. }
            | LocalRequest::ServiceReport
            | LocalRequest::Shutdown
            | LocalRequest::ShutdownIfIdle { .. }
            | LocalRequest::StartAccountSignIn { .. }
            | LocalRequest::CancelAccountSignIn { .. }
    )
}

pub(crate) struct RemoteClient {
    transport: Arc<KeyedTransport<Way>>,
    home: PeerIdentity,
    target: RwLock<RouteTarget>,
    racer: RouteRacer,
    line: AsyncMutex<Option<LiveConnection>>,
    line_reset: watch::Sender<()>,
    command_timeout: Duration,
    upgrade_timeout: Duration,
    health: watch::Sender<SessionHealth>,
    held: Mutex<VecDeque<LocalRequest>>,
    held_path: Option<PathBuf>,
    last_cursor: Mutex<(Cursor, Option<LocalView>)>,
    next_key: AtomicU64,
    epoch: u64,
}

impl RemoteClient {
    async fn pull_snapshot(&self) -> io::Result<(String, Shared)> {
        orbist_trace::skip!("Snapshots bypass the offline mutation queue and reply cache");
        let mut live = self.dial().await.map_err(io::Error::other)?;
        send(&mut live.connection, &SnapshotRequest::Pull).await?;
        let snapshot = receive::<Option<Shared>>(&mut live.connection)
            .await?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "no snapshot shared with this device",
                )
            })?;
        Ok((live.connection.peer().node_key.0.clone(), snapshot))
    }

    pub(crate) async fn open(directory: &Path, config: RaceConfig) -> io::Result<Self> {
        orbist_trace::skip!(
            "RemoteClient::open is a storage helper and its caller records the resulting transition"
        );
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
        orbist_trace::skip!(
            "Connect helper whose success and failure are traced by mark_connected and mark_failed"
        );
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
            line_reset: watch::Sender::new(()),
            command_timeout: config.open_timeout,
            upgrade_timeout: config.upgrade_timeout.min(UPGRADE_TIMEOUT),
            health,
            held: Mutex::new(VecDeque::new()),
            held_path: None,
            last_cursor: Mutex::new((Cursor { epoch, seq: 0 }, None)),
            next_key: AtomicU64::new(1),
            epoch,
        }
    }

    pub(crate) fn with_held_store(mut self, path: PathBuf) -> Self {
        orbist_trace::skip!("Builder that sets the held-request store path");
        let existing = load_held(&path);
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = existing;
        self.held_path = Some(path);
        self
    }

    fn persist_held(&self, queue: &VecDeque<LocalRequest>) {
        orbist_trace::skip!(
            "RemoteClient::persist_held is a storage helper and its caller records the resulting transition"
        );
        if let Some(path) = &self.held_path
            && let Err(error) = save_held(path, queue)
        {
            orbist_trace::err!("remote: cannot save queued commands: {error}");
        }
    }

    pub(crate) fn health(&self) -> watch::Receiver<SessionHealth> {
        orbist_trace::skip!("Reads the health snapshot only");
        self.health.subscribe()
    }

    pub(crate) fn update_target(&self, target: RouteTarget) {
        orbist_trace::event!("remote.target_updated", "relay_enabled": target.relay_enabled);
        let config_ready = !target.direct_addresses.is_empty()
            || target.ssh.is_some()
            || (target.relay_enabled && target.relays.iter().any(|r| r.enabled));
        *self.target.write().unwrap_or_else(PoisonError::into_inner) = target;
        self.health.send_modify(|state| {
            state.config_ready = config_ready;
        });
    }

    pub(crate) fn held_count(&self) -> usize {
        orbist_trace::skip!(
            "RemoteClient::held_count is a pure read over its arguments and records nothing"
        );
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub(crate) async fn active_route(&self) -> Option<ActiveRoute> {
        orbist_trace::skip!(
            "RemoteClient::active_route is a pure read over its arguments and records nothing"
        );
        self.line
            .lock()
            .await
            .as_ref()
            .map(|live| live.route.clone())
    }

    fn current_target(&self) -> RouteTarget {
        orbist_trace::skip!(
            "RemoteClient::current_target is a pure read over its arguments and records nothing"
        );
        self.target
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn wrap_idempotent(&self, request: LocalRequest) -> LocalRequest {
        orbist_trace::skip!(
            "Wraps a request with an idempotency key, and the request body must stay out of the trace"
        );
        if needs_idempotency_key(&request) {
            let seq = self.next_key.fetch_add(1, Ordering::Relaxed);
            request.keyed(format!("remote-{}-{seq}", self.epoch))
        } else {
            request
        }
    }

    fn mark_connected(&self, route: &ActiveRoute) {
        orbist_trace::event!("remote.connected");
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
        orbist_trace::event!("remote.attempt_failed", "held": held);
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
        orbist_trace::skip!(
            "Dial attempt whose outcome is traced by mark_connected and mark_failed"
        );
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

    async fn reset_line(&self) {
        orbist_trace::event!("remote.line_reset");
        self.line_reset.send_replace(());
        *self.line.lock().await = None;
    }

    pub(crate) async fn ask(&self, request: LocalRequest) -> Result<LocalReply, NetError> {
        orbist_trace::skip!(
            "Sends one request over the established line, and request payloads must stay out of the trace"
        );
        let prepared = self.wrap_idempotent(request);
        let mut reset = self.line_reset.subscribe();
        for attempt in 0..2 {
            let mut guard = self.line.lock().await;
            let mut live = if let Some(live) = guard.take() {
                live
            } else {
                tokio::select! {
                    _ = reset.changed() => continue,
                    result = self.dial() => result?,
                }
            };
            let exchange = async {
                send(&mut live.connection, &prepared).await?;
                receive::<LocalReply>(&mut live.connection)
                    .await
                    .map_err(NetError::Io)
            };
            let result = tokio::select! {
                _ = reset.changed() => Err(NetError::Closed),
                reply = tokio::time::timeout(self.command_timeout, exchange) => {
                    reply.unwrap_or(Err(NetError::TimedOut))
                }
            };
            match result {
                Ok(reply) => {
                    self.mark_connected(&live.route);
                    *guard = Some(live);
                    return Ok(reply);
                }
                Err(error) if attempt == 1 => {
                    self.mark_failed(&error, false);
                    return Err(error);
                }
                Err(_) => {}
            }
        }
        Err(NetError::Closed)
    }

    pub(crate) async fn ask_or_hold(
        &self,
        request: LocalRequest,
    ) -> Result<Option<LocalReply>, NetError> {
        orbist_trace::skip!(
            "Request path whose payload must stay out of the trace; the held queue is traced when it flushes"
        );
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
        orbist_trace::event!("remote.held_flushed", "pending": self.held_count());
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

    pub(crate) async fn try_upgrade_command_line(&self) -> Option<ActiveRoute> {
        orbist_trace::event!("remote.upgrade_attempted");
        let reset = self.line_reset.subscribe();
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
        let mut guard = self.line.lock().await;
        if reset.has_changed().ok()? {
            return None;
        }
        *guard = Some(upgraded);
        self.mark_connected(&route);
        Some(route)
    }

    async fn watch_upgrade(
        &self,
        current: ActiveRoute,
        after: Duration,
    ) -> Option<(LiveConnection, LocalView)> {
        orbist_trace::skip!("Periodic upgrade poll; only an actual upgrade attempt is traced");
        tokio::time::sleep(after).await;
        let target = self.current_target();
        let candidate = self
            .racer
            .probe_upgrade(&self.transport, &self.home, &current, &target)
            .await?;
        tokio::time::timeout(self.upgrade_timeout, initial_view(candidate))
            .await
            .ok()?
    }

    pub(crate) async fn subscribe(self: &Arc<Self>) -> Result<RemoteSubscription, NetError> {
        orbist_trace::skip!("Opens a subscription whose route changes are traced when adopted");
        let mut live = self.dial().await?;
        send(&mut live.connection, &LocalRequest::Watch)
            .await
            .map_err(NetError::Io)?;
        let (cursor, last_view) = self
            .last_cursor
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let (route, frames, reader) = WholeReplyReader::start(live);
        Ok(RemoteSubscription {
            client: Arc::clone(self),
            route,
            frames,
            reader,
            heartbeat_seen: false,
            next_ping: 0,
            last_view,
            cursor,
        })
    }

    fn record_cursor(&self, cursor: Cursor, view: &LocalView) {
        orbist_trace::skip!("Per-view cursor update on the watch hot path");
        let mut guard = self
            .last_cursor
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.0 = cursor;
        guard.1 = Some(view.clone());
    }
}

type Frames = mpsc::Receiver<io::Result<LocalReply>>;

struct WholeReplyReader {
    task: JoinHandle<()>,
    writer: FramedConnection<WriteHalf<Stream>>,
}

impl WholeReplyReader {
    fn start(live: LiveConnection) -> (ActiveRoute, Frames, Self) {
        orbist_trace::skip!("Starts reading a reply whose payload must stay out of the trace");
        let (mut connection, writer) = live.connection.into_split();
        let (sender, frames) = mpsc::channel(FRAMES_IN_FLIGHT);
        let task = tokio::spawn(async move {
            loop {
                let read = receive::<LocalReply>(&mut connection).await;
                let failed = read.is_err();
                if sender.send(read).await.is_err() || failed {
                    return;
                }
            }
        });
        (live.route, frames, Self { task, writer })
    }
}

impl Drop for WholeReplyReader {
    fn drop(&mut self) {
        orbist_trace::skip!("Drop only releases a reader buffer");
        self.task.abort();
    }
}

pub(crate) struct RemoteSubscription {
    client: Arc<RemoteClient>,
    route: ActiveRoute,
    frames: Frames,
    reader: WholeReplyReader,
    heartbeat_seen: bool,
    next_ping: u64,
    last_view: Option<LocalView>,
    cursor: Cursor,
}

impl RemoteSubscription {
    pub(crate) const fn active_route(&self) -> &ActiveRoute {
        orbist_trace::skip!(
            "RemoteSubscription::active_route is a pure read over its arguments and records nothing"
        );
        &self.route
    }

    pub(crate) const fn confirmed_cursor(&self) -> Cursor {
        orbist_trace::skip!(
            "RemoteSubscription::confirmed_cursor is a pure read over its arguments and records nothing"
        );
        self.cursor
    }

    fn record_view(&mut self, view: LocalView) -> Option<LocalView> {
        orbist_trace::skip!("Per-view bookkeeping on the watch hot path");
        if self.last_view.as_ref() == Some(&view) {
            return None;
        }
        self.cursor.seq += 1;
        self.last_view = Some(view.clone());
        self.client.record_cursor(self.cursor, &view);
        self.client.health.send_modify(|state| {
            state.last_contact_ms = Some(now_ms());
            state.stale = false;
            state.confirmed_cursor = Some((self.cursor.epoch, self.cursor.seq));
        });
        Some(view)
    }

    fn absorb(&mut self, reply: LocalReply) -> Result<Option<LocalView>, NetError> {
        orbist_trace::skip!("Per-view merge on the watch hot path");
        match reply {
            LocalReply::View(view) => Ok(self.record_view(*view)),
            LocalReply::Refused { reason } => Err(NetError::Relay(reason)),
            _ => Ok(None),
        }
    }

    pub(crate) async fn next_view(&mut self) -> Result<LocalView, NetError> {
        orbist_trace::skip!("Waits for the next view on the watch stream and runs on every update");
        loop {
            let reply = self
                .frames
                .recv()
                .await
                .ok_or(NetError::Closed)?
                .map_err(NetError::Io)?;
            if let Some(view) = self.absorb(reply)? {
                return Ok(view);
            }
        }
    }

    fn adopt(&mut self, candidate: LiveConnection, view: LocalView) -> Option<LocalView> {
        orbist_trace::event!("remote.route_adopted");
        (self.route, self.frames, self.reader) = WholeReplyReader::start(candidate);
        self.heartbeat_seen = false;
        self.client.mark_connected(&self.route);
        self.record_view(view)
    }

    async fn probe(
        &mut self,
        timeout: Duration,
        mut deliver: impl FnMut(LocalView),
    ) -> ProbeOutcome {
        orbist_trace::skip!("Liveness probe poll; adoption and failure are traced elsewhere");
        let client = Arc::clone(&self.client);
        let route = self.route.clone();
        let fallback = async {
            tokio::time::sleep((timeout / 2).min(LEGACY_PROBE_DELAY)).await;
            let mut target = client.current_target();
            target
                .direct_addresses
                .retain(|addr| route.is_direct() && *addr == route.address);
            target.ssh = target.ssh.filter(|(addr, _)| {
                !route.is_direct() && !route.is_relayed() && *addr == route.address
            });
            target
                .relays
                .retain(|relay| route.is_relayed() && relay.address == route.address);
            let mut live = client
                .racer
                .connect(&client.transport, &client.home, &target)
                .await
                .ok()?;
            live.route = route;
            initial_view(live).await
        };
        self.next_ping = self.next_ping.wrapping_add(1);
        let ping = WatchPing {
            ping: self.next_ping,
        };
        let expected = ping.heartbeat();
        let exchange = async {
            if send(&mut self.reader.writer, &ping).await.is_err() {
                return ProbeOutcome::Dead;
            }
            tokio::pin!(fallback);
            loop {
                tokio::select! {
                    frame = self.frames.recv() => match frame {
                        Some(Ok(reply)) if reply == expected => {
                            self.heartbeat_seen = true;
                            return ProbeOutcome::Alive;
                        }
                        Some(Ok(reply)) => match self.absorb(reply) {
                            Ok(Some(view)) => deliver(view),
                            Ok(None) => {}
                            Err(_) => return ProbeOutcome::Dead,
                        },
                        Some(Err(_)) | None => return ProbeOutcome::Dead,
                    },
                    result = &mut fallback, if !self.heartbeat_seen => {
                        let Some((live, view)) = result else {
                            return ProbeOutcome::Dead;
                        };
                        if let Some(view) = self.adopt(live, view) {
                            deliver(view);
                        }
                        return ProbeOutcome::Alive;
                    }
                }
            }
        };
        tokio::time::timeout(timeout, exchange)
            .await
            .unwrap_or(ProbeOutcome::Dead)
    }
}

async fn initial_view(mut candidate: LiveConnection) -> Option<(LiveConnection, LocalView)> {
    orbist_trace::skip!(
        "initial_view is a storage helper and its caller records the resulting transition"
    );
    send(&mut candidate.connection, &LocalRequest::Watch)
        .await
        .ok()?;
    match receive::<LocalReply>(&mut candidate.connection).await {
        Ok(LocalReply::View(view)) => Some((candidate, *view)),
        _ => None,
    }
}

#[derive(Clone)]
struct WatchTiming {
    wake_check: Duration,
    config_check: Duration,
    upgrade_interval: fn() -> Duration,
    wall_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl Default for WatchTiming {
    fn default() -> Self {
        orbist_trace::skip!(
            "<WatchTiming as Default>::default only builds an in-memory value and no transition happens"
        );
        Self {
            wake_check: WAKE_CHECK_INTERVAL,
            config_check: CONFIG_CHECK_INTERVAL,
            upgrade_interval: || {
                DIRECT_UPGRADE_INTERVAL
                    + Duration::from_secs_f64(UPGRADE_JITTER.as_secs_f64() * jitter_sample())
            },
            wall_ms: Arc::new(now_ms),
        }
    }
}

struct WakeClock {
    wall_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    last_wall_ms: u64,
    last_mono: tokio::time::Instant,
}

impl WakeClock {
    fn new(wall_ms: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        orbist_trace::skip!(
            "WakeClock::new only builds an in-memory value and no transition happens"
        );
        let last_wall_ms = wall_ms();
        Self {
            wall_ms,
            last_wall_ms,
            last_mono: tokio::time::Instant::now(),
        }
    }

    fn check(&mut self) -> Option<WakeReason> {
        orbist_trace::skip!(
            "WakeClock::check is a pure decision or conversion and the caller records the outcome"
        );
        let wall = (self.wall_ms)();
        let mono = tokio::time::Instant::now();
        let reason = detect_clock_jump(
            self.last_wall_ms,
            wall,
            mono.saturating_duration_since(self.last_mono),
            CLOCK_JUMP_THRESHOLD,
        );
        self.last_wall_ms = wall;
        self.last_mono = mono;
        reason
    }
}

struct WatchLoop {
    watching: Arc<RemoteClient>,
    routes_dir: PathBuf,
    views: watch::Sender<LocalView>,
    timing: WatchTiming,
    owner: PeerRetryOwner,
    clock: WakeClock,
    origin: tokio::time::Instant,
    routes_seen: Option<Vec<u8>>,
}

impl WatchLoop {
    fn new(
        watching: Arc<RemoteClient>,
        routes_dir: PathBuf,
        views: watch::Sender<LocalView>,
        timing: WatchTiming,
    ) -> Self {
        orbist_trace::skip!(
            "WatchLoop::new only builds an in-memory value and no transition happens"
        );
        Self {
            clock: WakeClock::new(Arc::clone(&timing.wall_ms)),
            watching,
            routes_dir,
            views,
            timing,
            owner: PeerRetryOwner::new(),
            origin: tokio::time::Instant::now(),
            routes_seen: None,
        }
    }

    fn mono_ms(&self) -> u64 {
        orbist_trace::skip!(
            "WatchLoop::mono_ms is a pure read over its arguments and records nothing"
        );
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn reload_routes(&mut self) -> bool {
        orbist_trace::skip!(
            "Reloads saved routes from disk; the target update event records the effect"
        );
        let Ok(bytes) = fs::read(joined_path(&self.routes_dir)) else {
            return false;
        };
        if self.routes_seen.as_deref() == Some(bytes.as_slice()) {
            return false;
        }
        let first = self.routes_seen.is_none();
        self.routes_seen = Some(bytes);
        if let Ok(routes) = saved_routes(&self.routes_dir)
            && let Ok(target) = target_from_config(&routes)
        {
            self.watching.update_target(target);
        }
        !first
    }

    async fn run(mut self) {
        orbist_trace::skip!(
            "Outer watch loop; its hold, retry and wake transitions are traced individually"
        );
        loop {
            self.reload_routes();
            let wait = match self.watching.subscribe().await {
                Ok(subscription) => {
                    self.owner.on_connected(self.mono_ms());
                    self.hold(subscription).await.delay
                }
                Err(error) => {
                    orbist_trace::err!("remote: {error}");
                    self.owner.on_dial_failure(jitter_sample()).delay
                }
            };
            self.wait_to_retry(wait).await;
        }
    }

    async fn hold(&mut self, mut subscription: RemoteSubscription) -> RetryDecision {
        orbist_trace::event!("remote.watch_held");
        let mut commands = JoinSet::new();
        if self.watching.held_count() > 0 {
            let client = Arc::clone(&self.watching);
            commands.spawn(async move {
                client.flush_held().await.ok();
            });
        }
        let mut next_wake_check = tokio::time::Instant::now() + self.timing.wake_check;
        loop {
            let route = subscription.active_route().clone();
            let upgrade = self
                .watching
                .watch_upgrade(route.clone(), (self.timing.upgrade_interval)());
            tokio::pin!(upgrade);
            loop {
                tokio::select! {
                    incoming = subscription.next_view() => match incoming {
                        Ok(view) => {
                            self.views.send_replace(view);
                        }
                        Err(error) => {
                            commands.shutdown().await;
                            let cursor = subscription.confirmed_cursor();
                            orbist_trace::err!("remote: {error} (cursor {}:{})", cursor.epoch, cursor.seq);
                            self.watching.mark_failed(&error, false);
                            return self.owner.on_disconnected(self.mono_ms(), jitter_sample());
                        }
                    },
                    candidate = &mut upgrade, if route.is_relayed() => {
                        if let Some((live, initial)) = candidate {
                            if let Some(view) = subscription.adopt(live, initial) {
                                self.views.send_replace(view);
                            }
                            let client = Arc::clone(&self.watching);
                            commands.spawn(async move {
                                client.try_upgrade_command_line().await;
                            });
                        }
                        break;
                    }
                    () = tokio::time::sleep_until(next_wake_check) => {
                        next_wake_check = tokio::time::Instant::now() + self.timing.wake_check;
                        let Some(reason) = self.clock.check() else {
                            continue;
                        };
                        self.watching.reset_line().await;
                        let WakeAction::ProbePath { timeout } =
                            self.owner.on_wake(reason, route.is_direct(), self.mono_ms())
                        else {
                            continue;
                        };
                        let outcome = subscription.probe(timeout, |view| {
                            self.views.send_replace(view);
                        }).await;
                        if let ProbeAction::ReplacePath(replace) =
                            self.owner.on_probe_result(self.mono_ms(), outcome, jitter_sample())
                        {
                            commands.shutdown().await;
                            self.watching.mark_failed(&NetError::Closed, false);
                            return replace;
                        }
                        break;
                    }
                }
            }
        }
    }

    async fn retry_on_wake(&mut self, reason: WakeReason) -> bool {
        orbist_trace::event!("remote.retry_on_wake");
        self.watching.reset_line().await;
        self.owner.on_wake(reason, false, self.mono_ms()) == WakeAction::RetryNow
    }

    async fn wait_to_retry(&mut self, wait: Duration) {
        orbist_trace::skip!("Backoff sleep between watch attempts, with timing from the caller");
        let start = tokio::time::Instant::now();
        let deadline = start + wait;
        let mut next_wake_check = start + self.timing.wake_check;
        let mut next_config_check = start + self.timing.config_check;
        while tokio::time::Instant::now() < deadline {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => return,
                () = tokio::time::sleep_until(next_wake_check) => {
                    next_wake_check = tokio::time::Instant::now() + self.timing.wake_check;
                    if let Some(reason) = self.clock.check()
                        && self.retry_on_wake(reason).await
                    {
                        return;
                    }
                }
                () = tokio::time::sleep_until(next_config_check) => {
                    next_config_check =
                        tokio::time::Instant::now() + self.timing.config_check;
                    if self.reload_routes() && self.retry_on_wake(WakeReason::NetworkChanged).await {
                        return;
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
    orbist_trace::skip!("Spawns the watch loop task; its transitions are traced inside");
    tokio::spawn(WatchLoop::new(watching, routes_dir, views, WatchTiming::default()).run());
}

pub(crate) async fn proxy(directory: &Path) -> io::Result<()> {
    orbist_trace::skip!("Proxied request path whose payload must stay out of the trace");
    let remote = Arc::new(RemoteClient::open(directory, RaceConfig::default()).await?);
    let health = remote.health();
    let first = remote.ask(LocalRequest::View).await;
    let view = match first.map_err(|error| {
        io::Error::other(format!("the home did not accept this computer: {error}"))
    })? {
        LocalReply::View(view) => view,
        LocalReply::Refused { reason } => return Err(io::Error::other(reason)),
        _ => return Err(io::Error::other("the home sent no view")),
    };
    let (views, latest) = watch::channel(*view);
    let mut calls = local::listen(directory, latest)?.1;
    spawn_watch_loop(Arc::clone(&remote), directory.to_path_buf(), views);
    orbist_trace::out!("listening {}", directory.display());
    while let Some((request, reply, _, completion)) = calls.recv().await {
        if request == LocalRequest::Shutdown {
            local::acknowledge_shutdown(reply, completion).await;
            break;
        }
        if !allowed(Role::Worker, &request) {
            reply
                .send(LocalReply::Refused {
                    reason: "Use the host computer".into(),
                })
                .ok();
            continue;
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
                orbist_trace::err!("remote: {error}");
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
    use orbist_remote::paths::{REOPEN_BURST, RouteClass, retry_delay};
    use std::sync::atomic::AtomicUsize;

    #[cfg(unix)]
    mod sleep;

    #[cfg(not(unix))]
    #[test]
    #[ignore = "pausing the computer process needs SIGSTOP and SIGCONT, which Windows lacks; the in-process wake tests still run"]
    fn a_suspended_computer_probes_its_current_path_on_wake() {}

    pub(super) fn test_view(marker: &str) -> LocalView {
        LocalView {
            fleet: FleetView {
                authority: Some(0),
                ..FleetView::default()
            },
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
            sign_ins: Vec::new(),
            forge_sign_ins: Vec::new(),
            forge: None,
            workspace: String::new(),
            workspaces: Vec::new(),
            knowledge: Vec::new(),
            collections: Vec::new(),
            artifacts: Vec::new(),
            suggestions: Vec::new(),
            preferences: Vec::new(),
            pinned_notes: Vec::new(),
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
        directory: tempfile::TempDir,
        direct_addr: SocketAddr,
        _relay_server: RelayServer,
        relay_endpoint: RelayEndpoint,
        relay_tap: RelayTap,
        relay_token: String,
        home_identity: PeerIdentity,
        client_transport: Arc<KeyedTransport<Way>>,
        views_tx: watch::Sender<LocalView>,
        executed: Arc<AtomicU64>,
        connections: Arc<AtomicUsize>,
        roles: Allowed,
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
            while let Some((request, reply, _caller, _)) = calls_rx.recv().await {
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

    type HomeLine = FramedConnection<Stream>;
    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    async fn setup_relay_harness() -> TestResult<RelayTestHarness> {
        setup_harness(None, DeviceKey::generate()?).await
    }

    async fn scripted_home() -> TestResult<(RelayTestHarness, mpsc::UnboundedReceiver<HomeLine>)> {
        scripted_home_for(DeviceKey::generate()?).await
    }

    async fn scripted_home_for(
        client_key: DeviceKey,
    ) -> TestResult<(RelayTestHarness, mpsc::UnboundedReceiver<HomeLine>)> {
        let (tx, rx) = mpsc::unbounded_channel();
        Ok((setup_harness(Some(tx), client_key).await?, rx))
    }

    async fn next_request(
        incoming: &mut mpsc::UnboundedReceiver<HomeLine>,
    ) -> TestResult<(HomeLine, LocalRequest)> {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut line = incoming.recv().await.ok_or("no incoming connection")?;
            let request = receive(&mut line).await?;
            Ok((line, request))
        })
        .await?
    }

    async fn answer_ping(line: &mut HomeLine) -> TestResult<WatchPing> {
        let ping =
            tokio::time::timeout(Duration::from_secs(2), receive::<WatchPing>(line)).await??;
        send(line, &ping.heartbeat()).await?;
        Ok(ping)
    }

    async fn test_relay(home_pin: &str) -> TestResult<(RelayServer, RelayEndpoint, RelayTap)> {
        let relay_tap = RelayTap::default();
        let relay_token = "valid-relay-token".to_owned();
        let relay_server = RelayServer::bind_observed(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            [(home_pin.to_owned(), relay_token.clone())],
            relay_tap.clone(),
        )
        .await?;
        let relay_endpoint = RelayEndpoint {
            address: relay_server.local_address(),
            token: relay_token,
            primary: true,
            enabled: true,
        };

        Ok((relay_server, relay_endpoint, relay_tap))
    }

    async fn setup_harness(
        scripted: Option<mpsc::UnboundedSender<HomeLine>>,
        client_key: DeviceKey,
    ) -> TestResult<RelayTestHarness> {
        let home_key = DeviceKey::generate()?;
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

        let (relay_server, relay_endpoint, relay_tap) = test_relay(&home_pin).await?;
        let relay_token = relay_endpoint.token.clone();
        let roles: Allowed = Arc::new(RwLock::new(BTreeMap::from([(client_pin, Role::Worker)])));
        let (calls_tx, calls_rx) = mpsc::channel::<Call>(32);
        let (views_tx, views_rx) = watch::channel(test_view("v1"));
        let dedup = DedupCache::default();
        let executed = Arc::new(AtomicU64::new(0));
        let service_task = spawn_test_service(calls_rx, views_tx.clone(), Arc::clone(&executed));

        let directory = tempfile::tempdir()?;
        let desktops = Desktops {
            directory: Arc::from(directory.path()),
            roster: home_roster,
            roles: Arc::clone(&roles),
            pin: home_pin,
            addresses: vec![direct_addr],
            transport: Arc::clone(&home_transport),
            calls: calls_tx.clone(),
            views: views_rx.clone(),
            dedup: Arc::clone(&dedup),
            network: crate::service::cloud::NetworkGate::default(),
        };
        let connections = Arc::new(AtomicUsize::new(0));
        let accepted = Arc::clone(&connections);
        let served_directory = Arc::clone(&desktops.directory);
        let served_roles = Arc::clone(&roles);
        let direct_accept = tokio::spawn(async move {
            while let Ok(conn) = home_transport.accept().await {
                accepted.fetch_add(1, Ordering::SeqCst);
                if let Some(tx) = &scripted {
                    tx.send(conn).ok();
                    continue;
                }
                tokio::spawn(serve(
                    conn,
                    Arc::clone(&served_roles),
                    calls_tx.clone(),
                    views_rx.clone(),
                    Arc::clone(&dedup),
                    Arc::clone(&served_directory),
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
            directory,
            direct_addr,
            _relay_server: relay_server,
            relay_endpoint,
            relay_tap,
            relay_token,
            home_identity,
            client_transport,
            views_tx,
            executed,
            connections,
            roles,
            tasks: vec![relay_accept, direct_accept, service_task],
        })
    }

    fn big_view(marker: &str) -> LocalView {
        let mut view = test_view(marker);
        if let Some(machine) = view.machines.first_mut() {
            machine.name = format!("{marker}:{}", "x".repeat(MAX_FRAME_BYTES * 5 / 2));
        }
        view
    }

    fn fast_race() -> RaceConfig {
        RaceConfig {
            direct_head_start: Duration::from_millis(20),
            primary_head_start: Duration::from_millis(20),
            fallback_head_start: Duration::from_millis(40),
            open_timeout: Duration::from_secs(3),
            upgrade_timeout: Duration::from_secs(2),
        }
    }

    fn direct_client(harness: &RelayTestHarness) -> Arc<RemoteClient> {
        Arc::new(RemoteClient::connect_with(
            Arc::clone(&harness.client_transport),
            harness.home_identity.clone(),
            RouteTarget::new(vec![harness.direct_addr]),
            fast_race(),
        ))
    }

    fn write_routes(directory: &Path, addresses: Vec<SocketAddr>) -> io::Result<()> {
        let config = RouteConfig {
            pin: "test-pin".to_owned(),
            addresses,
            ssh: None,
            relays: Vec::new(),
            relay_enabled: false,
        };
        fs::write(joined_path(directory), serde_json::to_vec(&config)?)
    }

    fn unreachable_address() -> io::Result<SocketAddr> {
        std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?.local_addr()
    }

    fn skewed_clock(skew_ms: &Arc<AtomicU64>) -> Arc<dyn Fn() -> u64 + Send + Sync> {
        let skew = Arc::clone(skew_ms);
        Arc::new(move || now_ms() + skew.load(Ordering::SeqCst))
    }

    fn quick_timing(skew_ms: &Arc<AtomicU64>) -> WatchTiming {
        WatchTiming {
            wake_check: Duration::from_millis(2),
            config_check: Duration::from_millis(20),
            upgrade_interval: || DIRECT_UPGRADE_INTERVAL,
            wall_ms: skewed_clock(skew_ms),
        }
    }

    async fn marker_seen(
        views: &mut watch::Receiver<LocalView>,
        marker: &str,
    ) -> Result<LocalView, Box<dyn std::error::Error>> {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let current = views.borrow_and_update().clone();
                if view_marker(&current).is_some_and(|name| name.starts_with(marker)) {
                    return Ok(current);
                }
                views.changed().await?;
            }
        })
        .await?
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn watch_loop_reads_multi_frame_views_whole_while_wake_checks_fire()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = setup_relay_harness().await?;
        let routes = tempfile::tempdir()?;
        write_routes(routes.path(), vec![harness.direct_addr])?;
        let client = direct_client(&harness);
        let (views, mut seen) = watch::channel(test_view("start"));
        let skew = Arc::new(AtomicU64::new(0));
        let ahead = Arc::clone(&skew);
        let ticking = tokio::spawn(async move {
            loop {
                ahead.fetch_add(7_000, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        });
        let timing = quick_timing(&skew);
        let watching = tokio::spawn(
            WatchLoop::new(
                Arc::clone(&client),
                routes.path().to_path_buf(),
                views,
                timing,
            )
            .run(),
        );
        marker_seen(&mut seen, "v1").await?;
        for round in 0..6 {
            let marker = format!("big-{round}");
            harness
                .views_tx
                .send_modify(|view| *view = big_view(&marker));
            let arrived = marker_seen(&mut seen, &marker).await?;
            assert_eq!(
                arrived.machines.first().map(|machine| machine.name.len()),
                Some(marker.len() + 1 + MAX_FRAME_BYTES * 5 / 2),
                "round {round} arrived whole"
            );
        }
        assert_eq!(
            harness.connections.load(Ordering::SeqCst),
            1,
            "wake probes kept the flowing subscription instead of replacing it"
        );
        ticking.abort();
        watching.abort();
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn probe_proves_life_of_the_subscription_itself_and_keeps_a_quiet_path()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = setup_relay_harness().await?;
        let client = direct_client(&harness);
        let mut sub = client.subscribe().await?;
        assert!(client.active_route().await.is_none());

        let mut delivered = Vec::new();
        assert_eq!(
            sub.probe(Duration::from_secs(5), |view| delivered.push(view))
                .await,
            ProbeOutcome::Alive,
            "the home answers a ping sent before its first view arrives"
        );
        assert_eq!(delivered.len(), 1);
        assert!(sub.heartbeat_seen);

        assert_eq!(
            sub.probe(Duration::from_secs(3), |view| delivered.push(view))
                .await,
            ProbeOutcome::Alive,
            "a heartbeat proves an idle path is alive"
        );
        assert!(sub.heartbeat_seen);
        assert_eq!(delivered.len(), 1);
        assert_eq!(harness.connections.load(Ordering::SeqCst), 1);
        harness
            .views_tx
            .send_modify(|view| *view = big_view("after-quiet"));
        let next = sub.next_view().await?;
        assert!(view_marker(&next).is_some_and(|name| name.starts_with("after-quiet")));

        harness
            .views_tx
            .send_modify(|view| *view = test_view("flowing"));
        tokio::time::timeout(Duration::from_secs(3), async {
            while sub.frames.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert_eq!(
            sub.probe(Duration::from_secs(5), |view| delivered.push(view))
                .await,
            ProbeOutcome::Alive
        );
        assert_eq!(
            delivered.last().and_then(view_marker),
            Some("flowing"),
            "a view that arrives during the probe is delivered, not lost"
        );

        harness
            .roles
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        harness
            .views_tx
            .send_modify(|view| *view = test_view("revoked"));
        assert_eq!(
            sub.probe(Duration::from_secs(5), |view| delivered.push(view))
                .await,
            ProbeOutcome::Dead
        );
        Ok(())
    }

    #[tokio::test]
    async fn approved_snapshot_closes_revoked_session_without_reply() -> TestResult {
        let home = setup_relay_harness().await?;
        let client = direct_client(&home);
        let mut live = client.dial().await?;
        send(&mut live.connection, &LocalRequest::View).await?;
        assert!(matches!(
            receive::<LocalReply>(&mut live.connection).await?,
            LocalReply::View(_)
        ));
        home.roles.write().unwrap().clear();
        send(&mut live.connection, &SnapshotRequest::Pull).await?;
        assert!(
            tokio::time::timeout(Duration::from_secs(5), receive_bytes(&mut live.connection))
                .await?
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn approved_snapshot_rejects_unsequenced_files() -> TestResult {
        let (home, mut incoming) = scripted_home().await?;
        let client = direct_client(&home);
        let pull = tokio::spawn(async move { client.pull_snapshot().await });
        let mut line = tokio::time::timeout(Duration::from_secs(5), incoming.recv())
            .await?
            .ok_or("missing snapshot request")?;
        let _: SnapshotRequest = receive(&mut line).await?;
        send(
            &mut line,
            &BTreeMap::from([(".orbist/config.toml", "version=1")]),
        )
        .await?;
        assert_eq!(pull.await?.unwrap_err().kind(), io::ErrorKind::InvalidData);
        Ok(())
    }

    #[tokio::test]
    async fn approved_snapshot_uses_private_transport_and_checks_live_roles() -> TestResult {
        let home = setup_relay_harness().await?;
        let direct = direct_client(&home);
        let relay = RemoteClient::connect_with(
            Arc::clone(&home.client_transport),
            home.home_identity.clone(),
            RouteTarget::new(vec![]).with_relays(vec![home.relay_endpoint.clone()], true),
            fast_race(),
        );
        let pin = home.roles.read().unwrap().keys().next().unwrap().clone();
        let data = home.directory.path();
        let marker = "version=1\n# private configuration marker";
        let files = BTreeMap::from([(".orbist/config.toml".into(), marker.as_bytes().to_vec())]);
        orbist_engine::setup::inherited::approve(data, "one", &files, &[])?;
        assert_eq!(
            direct.pull_snapshot().await.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        orbist_engine::setup::inherited::approve(data, "two", &files, std::slice::from_ref(&pin))?;
        for client in [direct.as_ref(), &relay] {
            let (fingerprint, snapshot) = client.pull_snapshot().await?;
            assert_eq!(fingerprint, home.home_identity.node_key.0);
            assert!(snapshot.sequence > 0);
            assert_eq!(snapshot.files[".orbist/config.toml"], marker);
        }
        assert!(!home.relay_tap.is_empty());
        assert!(
            !home
                .relay_tap
                .contains_slice(b"private configuration marker")
        );
        home.roles.write().unwrap().insert(pin, Role::Phone);
        assert_eq!(
            direct.pull_snapshot().await.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            relay.pull_snapshot().await.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(home.executed.load(Ordering::SeqCst), 0);
        assert!(matches!(
            direct.ask(LocalRequest::View).await?,
            LocalReply::View(_)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn unroled_peer_is_refused_before_the_snapshot_path() -> TestResult {
        let home = setup_relay_harness().await?;
        let direct = direct_client(&home);
        let pin = home.roles.read().unwrap().keys().next().unwrap().clone();
        let files = BTreeMap::from([(".orbist/config.toml".into(), b"version=1\n".to_vec())]);
        orbist_engine::setup::inherited::approve(
            home.directory.path(),
            "one",
            &files,
            std::slice::from_ref(&pin),
        )?;
        home.roles.write().unwrap().clear();
        let error = direct.pull_snapshot().await.unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(home.executed.load(Ordering::SeqCst), 0);
        Ok(())
    }

    #[tokio::test]
    async fn idle_relay_sends_no_heartbeats_until_probed() -> TestResult {
        let home = setup_relay_harness().await?;
        let client = Arc::new(RemoteClient::connect_with(
            Arc::clone(&home.client_transport),
            home.home_identity.clone(),
            RouteTarget::new(vec![]).with_relays(vec![home.relay_endpoint.clone()], true),
            fast_race(),
        ));
        let mut sub = client.subscribe().await?;
        sub.next_view().await?;
        let cursor = sub.confirmed_cursor();
        assert!(sub.active_route().is_relayed());
        assert!(
            tokio::time::timeout(Duration::from_millis(1100), sub.frames.recv())
                .await
                .is_err()
        );
        let mut delivered = Vec::new();
        assert_eq!(
            sub.probe(Duration::from_secs(3), |view| delivered.push(view))
                .await,
            ProbeOutcome::Alive
        );
        assert!(sub.heartbeat_seen);
        assert_eq!(delivered, []);
        assert_eq!(sub.confirmed_cursor(), cursor);
        Ok(())
    }

    #[tokio::test]
    async fn ordinary_views_and_stale_heartbeats_cannot_answer_a_new_ping() -> TestResult {
        let (home, mut incoming) = scripted_home().await?;
        let client = direct_client(&home);
        let mut sub = client.subscribe().await?;
        let (mut line, request) = next_request(&mut incoming).await?;
        assert_eq!(request, LocalRequest::Watch);
        let (updates, mut seen) = watch::channel(test_view("start"));
        let (outcome, first) = tokio::join!(
            sub.probe(Duration::from_secs(2), |view| {
                updates.send_replace(view);
            }),
            async {
                let ping =
                    tokio::time::timeout(Duration::from_secs(2), receive::<WatchPing>(&mut line))
                        .await??;
                send(
                    &mut line,
                    &LocalReply::View(Box::new(test_view("before-answer"))),
                )
                .await?;
                tokio::time::timeout(
                    Duration::from_secs(2),
                    marker_seen(&mut seen, "before-answer"),
                )
                .await??;
                send(&mut line, &ping.heartbeat()).await?;
                TestResult::Ok(ping)
            }
        );
        assert_eq!(outcome, ProbeOutcome::Alive);
        let first = first?;
        let mut delivered = Vec::new();
        let (outcome, sent) = tokio::join!(
            sub.probe(Duration::from_millis(300), |view| delivered.push(view)),
            async {
                let second =
                    tokio::time::timeout(Duration::from_secs(2), receive::<WatchPing>(&mut line))
                        .await??;
                assert_ne!(first.ping, second.ping);
                send(&mut line, &first.heartbeat()).await?;
                send(&mut line, &LocalReply::Done).await?;
                send(
                    &mut line,
                    &LocalReply::View(Box::new(test_view("during-probe"))),
                )
                .await?;
                TestResult::Ok(())
            }
        );
        sent?;
        assert_eq!(outcome, ProbeOutcome::Dead);
        assert_eq!(delivered.last().and_then(view_marker), Some("during-probe"));
        assert_eq!(home.connections.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[tokio::test]
    async fn half_open_watch_times_out_after_sleep_and_health_leaves_connected() -> TestResult {
        let (home, mut incoming) = scripted_home().await?;
        let client = direct_client(&home);
        let mut sub = client.subscribe().await?;
        let (mut line, request) = next_request(&mut incoming).await?;
        assert_eq!(request, LocalRequest::Watch);
        send(&mut line, &LocalReply::View(Box::new(test_view("live")))).await?;
        sub.next_view().await?;
        let (outcome, answer) = tokio::join!(
            sub.probe(Duration::from_secs(2), drop),
            answer_ping(&mut line)
        );
        answer?;
        assert_eq!(outcome, ProbeOutcome::Alive);
        assert!(sub.heartbeat_seen);

        let skew = Arc::new(AtomicU64::new(0));
        let (views, _) = watch::channel(test_view("live"));
        let mut watching = WatchLoop::new(
            Arc::clone(&client),
            PathBuf::new(),
            views,
            quick_timing(&skew),
        );
        watching.owner.on_connected(0);
        skew.store(7_200_000, Ordering::SeqCst);
        let wait = tokio::time::timeout(Duration::from_secs(4), watching.hold(sub)).await?;
        assert!(!wait.delay.is_zero());
        assert_eq!(watching.owner.failures(), 1);
        let health = client.health();
        assert_eq!(health.borrow().connection, ConnectionState::Reconnecting);
        assert!(health.borrow().active_route.is_none());
        assert_eq!(home.connections.load(Ordering::SeqCst), 1);
        drop(line);
        Ok(())
    }

    #[tokio::test]
    async fn older_home_without_heartbeats_resumes_on_the_same_route() -> TestResult {
        let (home, mut incoming) = scripted_home().await?;
        let client = direct_client(&home);
        let mut sub = client.subscribe().await?;
        let route = sub.active_route().clone();
        let (mut quiet, request) = next_request(&mut incoming).await?;
        assert_eq!(request, LocalRequest::Watch);
        let view = LocalReply::View(Box::new(test_view("before")));
        send(&mut quiet, &view).await?;
        sub.next_view().await?;
        let before = sub.confirmed_cursor();

        let mut delivered = Vec::new();
        let (outcome, fresh) = tokio::join!(
            sub.probe(Duration::from_secs(3), |view| delivered.push(view)),
            async {
                let _: WatchPing =
                    tokio::time::timeout(Duration::from_secs(2), receive(&mut quiet)).await??;
                let (mut fresh, request) = next_request(&mut incoming).await?;
                assert_eq!(request, LocalRequest::Watch);
                send(&mut fresh, &view).await?;
                TestResult::Ok(fresh)
            }
        );
        let mut fresh = fresh?;
        assert_eq!(outcome, ProbeOutcome::Alive);
        assert_eq!(sub.active_route(), &route);
        assert_eq!(sub.confirmed_cursor(), before);
        assert_eq!(delivered, []);
        send(&mut fresh, &LocalReply::View(Box::new(test_view("after")))).await?;
        let next = tokio::time::timeout(Duration::from_secs(2), sub.next_view()).await??;
        assert_eq!(view_marker(&next), Some("after"));
        assert_eq!(sub.confirmed_cursor().seq, before.seq + 1);
        assert!(client.active_route().await.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn command_timeouts_discard_both_lines_and_reuse_the_prepared_key() -> TestResult {
        let (home, mut incoming) = scripted_home().await?;
        let mut client = direct_client(&home);
        Arc::get_mut(&mut client)
            .ok_or("unexpected shared client")?
            .command_timeout = Duration::from_millis(100);
        let request = LocalRequest::AddProject {
            folder: "/tmp/commands".into(),
            goal: "once".into(),
        };
        let (result, requests) = tokio::join!(client.ask(request), async {
            let (_first, original) = next_request(&mut incoming).await?;
            let (mut second, retry) = next_request(&mut incoming).await?;
            assert!(matches!(original, LocalRequest::Keyed { .. }));
            assert_eq!(original, retry);
            assert!(
                tokio::time::timeout(Duration::from_secs(2), second.receive())
                    .await?
                    .is_err()
            );
            TestResult::Ok(())
        });
        requests?;
        assert!(matches!(result, Err(NetError::TimedOut)));
        assert!(client.active_route().await.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn wake_interrupts_a_stalled_flush_without_losing_the_held_key() -> TestResult {
        let (home, mut incoming) = scripted_home().await?;
        let directory = tempfile::tempdir()?;
        let saved = held_path(directory.path());
        let client = Arc::new(
            RemoteClient::connect_with(
                Arc::clone(&home.client_transport),
                home.home_identity.clone(),
                RouteTarget::new(vec![]).with_relays(vec![home.relay_endpoint.clone()], false),
                fast_race(),
            )
            .with_held_store(saved.clone()),
        );
        let request = LocalRequest::AddProject {
            folder: "/tmp/held".into(),
            goal: "queued".into(),
        };
        assert_eq!(client.ask_or_hold(request).await?, None);
        let original = load_held(&saved)
            .pop_front()
            .ok_or("command not persisted")?;
        assert!(matches!(original, LocalRequest::Keyed { .. }));
        client.update_target(RouteTarget::new(vec![home.direct_addr]));
        let skew = Arc::new(AtomicU64::new(0));
        let (views, mut seen) = watch::channel(test_view("start"));
        let watching = WatchLoop::new(
            Arc::clone(&client),
            directory.path().into(),
            views,
            quick_timing(&skew),
        );
        let task = tokio::spawn(watching.run());
        let (mut watch, request) = next_request(&mut incoming).await?;
        assert_eq!(request, LocalRequest::Watch);
        let (stalled, queued) = next_request(&mut incoming).await?;
        assert_eq!(queued, original);
        send(
            &mut watch,
            &LocalReply::View(Box::new(test_view("during-flush"))),
        )
        .await?;
        tokio::time::timeout(
            Duration::from_secs(1),
            marker_seen(&mut seen, "during-flush"),
        )
        .await??;

        skew.store(120_000, Ordering::SeqCst);
        answer_ping(&mut watch).await?;
        let (mut fresh, resent) =
            tokio::time::timeout(Duration::from_secs(2), next_request(&mut incoming)).await??;
        assert_eq!(resent, original);
        assert_eq!(load_held(&saved).front(), Some(&original));
        send(&mut fresh, &LocalReply::Done).await?;
        send(
            &mut watch,
            &LocalReply::View(Box::new(test_view("after-wake"))),
        )
        .await?;
        marker_seen(&mut seen, "after-wake").await?;
        tokio::time::timeout(Duration::from_secs(2), async {
            while client.held_count() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert!(load_held(&saved).is_empty());
        task.abort();
        drop(stalled);
        Ok(())
    }

    #[tokio::test]
    async fn wake_finds_a_revoked_home_and_climbs_the_existing_ladder() -> TestResult {
        let home = setup_relay_harness().await?;
        let client = direct_client(&home);
        let mut sub = client.subscribe().await?;
        let (views, _) = watch::channel(sub.next_view().await?);
        let skew = Arc::new(AtomicU64::new(0));
        let mut watching = WatchLoop::new(
            Arc::clone(&client),
            PathBuf::new(),
            views,
            quick_timing(&skew),
        );
        for _ in 0..3 {
            watching.owner.on_dial_failure(0.0);
        }
        watching.owner.on_connected(0);
        let mut wake = client.line_reset.subscribe();
        skew.store(120_000, Ordering::SeqCst);
        let (decision, revoked) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(4), watching.hold(sub)),
            async {
                tokio::time::timeout(Duration::from_secs(2), wake.changed()).await??;
                home.roles
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clear();
                home.views_tx.send_replace(test_view("revoked"));
                TestResult::Ok(())
            }
        );
        revoked?;
        assert!(decision?.delay >= retry_delay(3.0, 0.0, false));
        assert_eq!(watching.owner.failures(), 4);
        assert_eq!(
            client.health().borrow().connection,
            ConnectionState::Reconnecting
        );
        Ok(())
    }

    #[tokio::test]
    async fn disconnect_marks_health_reconnecting_before_waiting() -> TestResult {
        let (home, mut incoming) = scripted_home().await?;
        let client = direct_client(&home);
        let sub = client.subscribe().await?;
        let (line, request) = next_request(&mut incoming).await?;
        assert_eq!(request, LocalRequest::Watch);
        drop(line);
        let (views, _) = watch::channel(test_view("start"));
        let mut watching = WatchLoop::new(
            Arc::clone(&client),
            PathBuf::new(),
            views,
            WatchTiming::default(),
        );
        watching.owner.on_connected(0);
        let wait = tokio::time::timeout(Duration::from_secs(2), watching.hold(sub)).await?;
        assert!(!wait.delay.is_zero());
        assert_eq!(
            client.health().borrow().connection,
            ConnectionState::Reconnecting
        );
        assert!(client.health().borrow().failure_reason.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn wake_and_route_edit_cannot_end_the_burst_pause() -> TestResult {
        let home = setup_relay_harness().await?;
        let client = direct_client(&home);
        client.ask(LocalRequest::View).await?;
        let directory = tempfile::tempdir()?;
        write_routes(directory.path(), vec![unreachable_address()?])?;
        let (views, _) = watch::channel(test_view("start"));
        let skew = Arc::new(AtomicU64::new(0));
        let mut watching = WatchLoop::new(
            Arc::clone(&client),
            directory.path().into(),
            views,
            quick_timing(&skew),
        );
        watching.reload_routes();
        let mut wait = Duration::ZERO;
        for i in 0..=REOPEN_BURST {
            watching.owner.on_connected(0);
            let decision = watching.owner.on_disconnected(0, 0.0);
            assert_eq!(decision.burst_capped, i == REOPEN_BURST);
            wait = decision.delay;
        }
        let failures = watching.owner.failures();
        write_routes(directory.path(), vec![home.direct_addr])?;
        skew.store(7_200_000, Ordering::SeqCst);
        assert!(
            tokio::time::timeout(Duration::from_millis(150), watching.wait_to_retry(wait))
                .await
                .is_err()
        );
        assert_eq!(
            client.current_target().direct_addresses,
            vec![home.direct_addr]
        );
        assert!(client.active_route().await.is_none());
        assert_eq!(watching.owner.failures(), failures);
        Ok(())
    }

    #[tokio::test]
    async fn stalled_upgrade_first_view_times_out_and_leaves_relay_live() -> TestResult {
        let (home, mut incoming) = scripted_home().await?;
        let client = Arc::new(RemoteClient::connect_with(
            Arc::clone(&home.client_transport),
            home.home_identity.clone(),
            RouteTarget::new(vec![]).with_relays(vec![home.relay_endpoint.clone()], true),
            RaceConfig {
                upgrade_timeout: Duration::from_millis(500),
                ..fast_race()
            },
        ));
        let mut sub = client.subscribe().await?;
        sub.next_view().await?;
        assert!(sub.active_route().is_relayed());
        client.update_target(RouteTarget::new(vec![home.direct_addr]));
        let (candidate, stalled) = tokio::join!(
            tokio::time::timeout(
                Duration::from_secs(3),
                client.watch_upgrade(sub.route.clone(), Duration::ZERO)
            ),
            async {
                let (mut line, request) = next_request(&mut incoming).await?;
                assert_eq!(request, LocalRequest::Watch);
                assert!(
                    tokio::time::timeout(Duration::from_secs(2), line.receive())
                        .await?
                        .is_err()
                );
                TestResult::Ok(())
            }
        );
        stalled?;
        assert!(candidate?.is_none());
        home.views_tx.send_replace(test_view("still-on-relay"));
        let next = tokio::time::timeout(Duration::from_secs(2), sub.next_view()).await??;
        assert_eq!(view_marker(&next), Some("still-on-relay"));
        assert!(sub.active_route().is_relayed());
        Ok(())
    }

    #[tokio::test]
    async fn wake_during_upgrade_discards_the_candidate_and_keeps_delivering() -> TestResult {
        let (home, mut incoming) = scripted_home().await?;
        let client = Arc::new(RemoteClient::connect_with(
            Arc::clone(&home.client_transport),
            home.home_identity.clone(),
            RouteTarget::new(vec![]).with_relays(vec![home.relay_endpoint.clone()], true),
            RaceConfig {
                upgrade_timeout: UPGRADE_TIMEOUT,
                ..fast_race()
            },
        ));
        client.ask(LocalRequest::View).await?;
        let sub = client.subscribe().await?;
        let skew = Arc::new(AtomicU64::new(0));
        let mut timing = quick_timing(&skew);
        timing.upgrade_interval = || Duration::from_millis(30);
        let (views, mut seen) = watch::channel(test_view("start"));
        let mut watching = WatchLoop::new(Arc::clone(&client), PathBuf::new(), views, timing);
        watching.owner.on_connected(0);
        client.update_target(
            RouteTarget::new(vec![home.direct_addr])
                .with_relays(vec![home.relay_endpoint.clone()], true),
        );
        let task = tokio::spawn(async move { watching.hold(sub).await });
        let (mut candidate, request) = next_request(&mut incoming).await?;
        assert_eq!(request, LocalRequest::Watch);
        home.views_tx.send_replace(test_view("during-upgrade"));
        tokio::time::timeout(
            Duration::from_secs(2),
            marker_seen(&mut seen, "during-upgrade"),
        )
        .await??;
        skew.store(120_000, Ordering::SeqCst);
        assert!(
            tokio::time::timeout(Duration::from_secs(3), candidate.receive())
                .await?
                .is_err()
        );
        assert!(client.active_route().await.is_none());
        home.views_tx.send_replace(test_view("after-probe"));
        tokio::time::timeout(
            Duration::from_secs(2),
            marker_seen(&mut seen, "after-probe"),
        )
        .await??;
        assert_eq!(
            client
                .health()
                .borrow()
                .active_route
                .as_ref()
                .map(|r| r.class),
            Some(RouteClass::PrimaryRelay)
        );
        task.abort();
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn wake_while_disconnected_skips_the_backoff() -> Result<(), Box<dyn std::error::Error>> {
        let harness = setup_relay_harness().await?;
        let routes = tempfile::tempdir()?;
        write_routes(routes.path(), vec![unreachable_address()?])?;
        let client = direct_client(&harness);
        let (views, _seen) = watch::channel(test_view("start"));
        let skew = Arc::new(AtomicU64::new(0));
        let mut watching = WatchLoop::new(
            client,
            routes.path().to_path_buf(),
            views,
            quick_timing(&skew),
        );
        watching.reload_routes();
        for _ in 0..4 {
            watching.owner.on_dial_failure(1.0);
        }
        assert_eq!(watching.owner.failures(), 4);

        let waited = tokio::time::timeout(
            Duration::from_millis(300),
            watching.wait_to_retry(Duration::from_secs(300)),
        )
        .await;
        assert!(waited.is_err(), "no wake, so the backoff holds");
        assert_eq!(watching.owner.failures(), 4);

        let sleeping = Arc::clone(&skew);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            sleeping.store(120_000, Ordering::SeqCst);
        });
        tokio::time::timeout(
            Duration::from_secs(10),
            watching.wait_to_retry(Duration::from_secs(300)),
        )
        .await?;
        assert_eq!(watching.owner.failures(), 0);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn route_change_while_disconnected_reloads_routes_and_retries_now()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = setup_relay_harness().await?;
        let routes = tempfile::tempdir()?;
        write_routes(routes.path(), vec![unreachable_address()?])?;
        let client = direct_client(&harness);
        let (views, mut seen) = watch::channel(test_view("start"));
        let skew = Arc::new(AtomicU64::new(0));
        let mut watching = WatchLoop::new(
            Arc::clone(&client),
            routes.path().to_path_buf(),
            views,
            quick_timing(&skew),
        );
        assert!(!watching.reload_routes(), "the first look only loads");
        for _ in 0..4 {
            watching.owner.on_dial_failure(1.0);
        }
        let rewrite = routes.path().to_path_buf();
        let direct = harness.direct_addr;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            write_routes(&rewrite, vec![direct]).ok();
        });
        tokio::time::timeout(
            Duration::from_secs(10),
            watching.wait_to_retry(Duration::from_secs(300)),
        )
        .await?;
        assert_eq!(client.current_target().direct_addresses, vec![direct]);
        assert_eq!(watching.owner.failures(), 0);

        write_routes(routes.path(), vec![unreachable_address()?])?;
        let (views, mut recovered) = watch::channel(test_view("start"));
        let running = tokio::spawn(
            WatchLoop::new(
                client,
                routes.path().to_path_buf(),
                views,
                quick_timing(&skew),
            )
            .run(),
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        write_routes(routes.path(), vec![harness.direct_addr])?;
        marker_seen(&mut recovered, "v1").await?;
        running.abort();
        let _ = &mut seen;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn live_commands_fallback_upgrade_and_dedup_over_real_relay_and_direct()
    -> Result<(), Box<dyn std::error::Error>> {
        let harness = setup_relay_harness().await?;
        let fast_config = fast_race();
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
        let (live, initial) = client
            .watch_upgrade(sub.route.clone(), Duration::ZERO)
            .await
            .ok_or("upgrade failed")?;
        during.extend(sub.adopt(live, initial));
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

        client.update_target(
            RouteTarget::new(vec![unreachable_port])
                .with_relays(vec![harness.relay_endpoint.clone()], false),
        );
        *client.line.lock().await = None;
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

    fn observed_run_view() -> LocalView {
        let mut view = test_view("worker-b");
        view.runs.push(orbist_protocol::RunView {
            steer_target: None,
            steer_delivered: false,
            task: "ORB-52".to_owned(),
            status: orbist_protocol::CrewStatus::Working,
            detail: "Provider started · worker-b  running tests".to_owned(),
            account: "acct-***1".to_owned(),
            provider: "claude".to_owned(),
            started: 6,
            ended: 0,
            tools: 0,
            tool_limit: 0,
            tools_held: false,
            recovery: None,
            directory: None,
        });
        view
    }

    #[tokio::test]
    async fn view_only_peer_observes_remote_run_but_every_control_is_refused() -> TestResult {
        let harness = setup_relay_harness().await?;
        let pins: Vec<String> = harness
            .roles
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        for pin in pins {
            harness
                .roles
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(pin, Role::Phone);
        }
        harness.views_tx.send_replace(observed_run_view());
        let client = direct_client(&harness);

        let LocalReply::View(view) = client.ask(LocalRequest::View).await? else {
            return Err("view-only peer could not read the task view".into());
        };
        let run = view.runs.first().ok_or("missing observed run")?;
        assert_eq!(run.status, orbist_protocol::CrewStatus::Working);
        assert_eq!(run.provider, "claude");
        assert_eq!(run.account, "acct-***1");
        assert!(run.detail.contains("worker-b"));
        assert!(view.cloud.is_none());

        let mut watching = client.subscribe().await?;
        let watched = tokio::time::timeout(Duration::from_secs(3), watching.next_view()).await??;
        assert_eq!(watched.runs, view.runs);

        let controls = [
            LocalRequest::Stop {
                task: "ORB-52".to_owned(),
            },
            LocalRequest::Steer {
                task: "ORB-52".to_owned(),
                message: "keep going".to_owned(),
            },
            LocalRequest::Retry {
                task: "ORB-52".to_owned(),
            },
            LocalRequest::Approve {
                lifetime: orbist_protocol::local::ApprovalLifetime::Once,
                approval: "approval-1".to_owned(),
                allow: true,
            },
            LocalRequest::Fleet(orbist_protocol::fleet::Action::StopTree {
                attempt: orbist_domain::tasks::AttemptRef {
                    task_id: orbist_domain::tasks::TaskId("ORB-52".to_owned()),
                    attempt_id: orbist_domain::tasks::AttemptId("1".to_owned()),
                },
            }),
            LocalRequest::AddProject {
                folder: "/tmp/observer".to_owned(),
                goal: "take over".to_owned(),
            }
            .keyed("observer-1".to_owned()),
        ];
        for request in controls {
            let reply = client.ask(request.clone()).await?;
            assert!(
                matches!(reply, LocalReply::Refused { .. }),
                "{request:?} was not refused: {reply:?}"
            );
        }
        assert_eq!(harness.executed.load(Ordering::SeqCst), 0);
        Ok(())
    }
}

#[test]
fn remote_roles_cannot_use_local_task_controls_or_read_lessons_and_command_records() {
    let requests = [
        LocalRequest::EditRule {
            rule: 0,
            edit: orbist_protocol::RuleEdit::Create,
        },
        LocalRequest::EditRule {
            rule: 0,
            edit: orbist_protocol::RuleEdit::PauseAll(false),
        },
        LocalRequest::RemoveRule { rule: 1 },
        LocalRequest::ExpireSession { task: "1".into() },
        LocalRequest::TeachLesson {
            project: 1,
            lesson: "lesson".into(),
        },
        LocalRequest::RecallLessons { project: 1 },
        LocalRequest::SaveRunbook {
            project: 1,
            name: "check".into(),
            steps: "pwd".into(),
        },
        LocalRequest::AllowCommands {
            task: "1".into(),
            limit: 1,
        },
        LocalRequest::WithdrawCommands { task: "1".into() },
        LocalRequest::RunCommand {
            task: "1".into(),
            command: "pwd".into(),
        },
        LocalRequest::CommandRecord { task: "1".into() },
        LocalRequest::ApplySetting {
            name: "theme".into(),
            revision: 1,
            value: "dark".into(),
        },
        LocalRequest::AppliedSettings,
        LocalRequest::DeviceSignIn {
            device: orbist_protocol::NodeKey("worker".into()),
        },
        LocalRequest::SetDeviceSetting {
            device: None,
            key: orbist_protocol::control::SettingKey::Cap,
            value: orbist_protocol::control::SettingValue::Balanced,
            base_revision: 0,
        },
        LocalRequest::StartHeavy {
            task: "1".into(),
            command: "pwd".into(),
        },
        LocalRequest::HeavyStatus,
        LocalRequest::StopHeavy,
        LocalRequest::PinTask { task: "1".into() },
        LocalRequest::CloseTask {
            task: "1".into(),
            at: 1,
        },
        LocalRequest::RetainTasks {
            cutoff: 1,
            confirmed: true,
        },
        LocalRequest::ExportHistory,
        LocalRequest::SetCopyRetention { days: Some(1) },
        LocalRequest::Shutdown,
        LocalRequest::ShutdownIfIdle { watching: 0 },
    ];
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in &requests {
            assert!(!allowed(role, request), "{role:?} {request:?}");
            assert!(!allowed(role, &request.clone().keyed("nested".into())));
        }
    }
}

#[test]
fn remote_roles_cannot_manage_grants() {
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in [
            LocalRequest::ReadPermissions,
            LocalRequest::RevokeAlways { id: "test".into() },
            LocalRequest::ApproveAlways {
                approval: "test".into(),
            },
            LocalRequest::Approve {
                approval: "test".into(),
                allow: true,
                lifetime: orbist_protocol::local::ApprovalLifetime::AlwaysV1,
            },
        ] {
            assert!(!allowed(role, &request));
            assert!(!allowed(role, &request.keyed("nested".into())));
        }
    }
}

#[test]
fn remote_roles_cannot_submit_secrets_or_mutate_account_settings() {
    let requests = [
        LocalRequest::Browser {
            task: "a".into(),
            action: orbist_protocol::local::BrowserAction::SignIn("private".into()),
        },
        LocalRequest::StoreCredential {
            name: "KEY".into(),
            value: orbist_protocol::Credential("private".into()),
        },
        LocalRequest::ConfigureAccount {
            identity: "claude-1".into(),
            setting: orbist_protocol::local::AccountSetting::Rename,
            value: "renamed".into(),
        },
        LocalRequest::AdmitSharedRun {
            identity: "claude-1".into(),
            workspace: "alpha".into(),
            run: "run-1".into(),
        },
        LocalRequest::PiKey {
            provider: "Grok".into(),
            key: orbist_protocol::Credential("private".into()),
        },
        LocalRequest::CustomEndpoint {
            base: "https://example.org".into(),
            key: orbist_protocol::Credential("private".into()),
        },
        LocalRequest::CheckSecret { name: "KEY".into() },
        LocalRequest::RemoveSecret { name: "KEY".into() },
        LocalRequest::StartAccountSignIn {
            provider: "claude".into(),
            device: false,
        },
        LocalRequest::AccountSignInCode {
            session: "sign-in-1".into(),
            code: "code".into(),
        },
        LocalRequest::CancelAccountSignIn {
            session: "sign-in-1".into(),
        },
    ];
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in &requests {
            assert!(!allowed(role, request), "{role:?} {request:?}");
            assert!(!allowed(role, &request.clone().keyed("nested".into())));
        }
    }
}

#[test]
fn only_device_login_is_relayed_to_its_requester() {
    let mut view = tests::test_view("host");
    view.cloud = Some(Box::default());
    view.sign_ins.push(orbist_protocol::AccountSignInView {
        session: "sign-in-1".into(),
        provider: "codex".into(),
        account: "codex-1".into(),
        state: orbist_protocol::AccountSignInState::Waiting,
        url: Some("https://auth.openai.com/codex/device".into()),
        device_code: Some("WXYZ-7K2Q".into()),
        needs_code: false,
        detail: String::new(),
        recovery: String::new(),
        install: String::new(),
        existing: false,
        reason: String::new(),
    });
    let peer = Caller::remote("peer", Role::Worker);
    let session = format!("{}:sign-in-1", peer.name);
    for request in [
        LocalRequest::StartAccountSignIn {
            provider: "codex".into(),
            device: true,
        },
        LocalRequest::StartAccountSignIn {
            provider: "claude".into(),
            device: true,
        },
        LocalRequest::StartAccountSignIn {
            provider: "antigravity".into(),
            device: true,
        },
        LocalRequest::View,
        LocalRequest::CancelAccountSignIn {
            session: session.clone(),
        },
    ] {
        assert!(allowed(Role::Worker, &request));
        assert!(!needs_idempotency_key(&request));
    }
    let mut own = view.clone();
    own.sign_ins[0].session = session;
    own.sign_ins[0].detail = "private-token".into();
    own.sign_ins[0].recovery = "private-token".into();
    for_peer(&mut own, &peer);
    assert_eq!(own.sign_ins[0].device_code.as_deref(), Some("WXYZ-7K2Q"));
    assert!(
        !serde_json::to_string(&own)
            .unwrap()
            .contains("private-token")
    );
    for_peer(&mut own, &Caller::remote("other", Role::Worker));
    assert_eq!(own.sign_ins.len(), 0);
    for_peer(&mut view, &peer);
    assert!(view.cloud.is_none());
    assert!(
        view.sign_ins.is_empty(),
        "sign-in codes never leave this machine"
    );
}

#[test]
fn remote_roles_cannot_run_or_see_forge_sign_in() {
    let requests = [
        LocalRequest::ConfigureIntegration {
            name: "demo".into(),
            endpoint: "/tmp/program".into(),
        },
        LocalRequest::CheckIntegration {
            name: "demo".into(),
        },
        LocalRequest::SetIntegrationPolicy {
            name: "demo".into(),
            action: "run".into(),
            ask: false,
        },
        LocalRequest::InvokeIntegration {
            name: "demo".into(),
            action: "run".into(),
            arguments: serde_json::json!({}),
            confirmed: true,
        },
        LocalRequest::StartForgeSignIn {
            forge: "github".into(),
            existing: true,
        },
        LocalRequest::CancelForgeSignIn {
            session: "forge-1".into(),
        },
        LocalRequest::EditProject {
            project: 1,
            edit: orbist_protocol::ProjectEdit::AskBeforeTools(false),
        },
        LocalRequest::EditProject {
            project: 1,
            edit: orbist_protocol::ProjectEdit::Grant("merge".into(), true),
        },
        LocalRequest::Deliver {
            task: "task".into(),
            update: "head".into(),
            action: "Merge".into(),
        },
        LocalRequest::DisconnectForge {
            forge: "github".into(),
        },
    ];
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in &requests {
            assert!(!allowed(role, request), "{role:?} {request:?}");
            assert!(!allowed(role, &request.clone().keyed("nested".into())));
        }
    }

    let mut view = tests::test_view("host");
    view.forge = Some("octocat".into());
    view.forge_sign_ins
        .push(orbist_protocol::AccountSignInView {
            session: "forge-1".into(),
            provider: "github".into(),
            account: String::new(),
            state: orbist_protocol::AccountSignInState::Waiting,
            url: Some("https://github.com/login/device".into()),
            device_code: Some("21A2-11BE".into()),
            needs_code: false,
            detail: String::new(),
            recovery: String::new(),
            install: String::new(),
            existing: true,
            reason: String::new(),
        });
    for_peer(&mut view, &Caller::remote("peer", Role::Worker));
    let sent = serde_json::to_string(&view).unwrap();
    assert_eq!(
        view.forge_sign_ins,
        [] as [orbist_protocol::AccountSignInView; 0]
    );
    assert_eq!(view.forge, None);
    assert!(!sent.contains("21A2-11BE"), "device codes stay local");
    assert!(!sent.contains("login/device"), "sign-in links stay local");
}

#[test]
fn remote_roles_cannot_inherit_local_cloud_authority() {
    use orbist_protocol::cloud::{ApprovedPrune, Change, UpgradeChoice};
    let view = orbist_protocol::cloud::CloudView::default();
    let rollback = LocalRequest::RollbackMove(Change::new(&view, view.workspace));
    let cleanup = LocalRequest::CleanupSource(Change::new(
        &view,
        ApprovedPrune {
            id: view.workspace,
            source: view.routes.primary,
        },
    ));
    let upgrade = LocalRequest::UpgradeService(Change::new(&view, UpgradeChoice::Automatic));
    let restore = LocalRequest::ConfirmRestore(orbist_protocol::cloud::Change::new(
        &view,
        orbist_protocol::cloud::Id::default(),
    ));
    let migrate = LocalRequest::ResumeMove(orbist_protocol::cloud::Change::new(
        &view,
        orbist_protocol::cloud::Id::default(),
    ));
    let set_network = LocalRequest::SetNetworkMode(orbist_protocol::cloud::Change::new(
        &view,
        orbist_protocol::cloud::NetworkMode::Offline,
    ));
    let request_kit = LocalRequest::RequestKitExport(orbist_protocol::cloud::Id::default());
    let export_kit = LocalRequest::ExportAccountKit(orbist_protocol::cloud::Change::new(
        &view,
        orbist_protocol::cloud::KitExport {
            request: orbist_protocol::cloud::Id::default(),
            kept_offline: true,
        },
    ));
    let retire_kit =
        LocalRequest::RetireAccountKit(orbist_protocol::cloud::Change::new(&view, true));
    let unlock = LocalRequest::UnlockWorkspace(orbist_protocol::cloud::Change::new(
        &view,
        orbist_protocol::cloud::UnlockRequest {
            workspace: orbist_protocol::cloud::Id::default(),
            method: orbist_protocol::cloud::UnlockMethod::AccountKit(String::new()),
        },
    ));
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in [
            &restore,
            &migrate,
            &rollback,
            &cleanup,
            &upgrade,
            &set_network,
            &request_kit,
            &export_kit,
            &retire_kit,
            &unlock,
        ] {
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

#[test]
fn remote_roles_cannot_manage_media_providers() {
    let requests = [
        LocalRequest::ConfigureMediaProvider {
            kind: orbist_protocol::MediaKind::Search,
            name: "brave".into(),
            model: String::new(),
            endpoint: "https://search.example/v1".into(),
            api_key: Some("sk-remote-blocked".into()),
        },
        LocalRequest::WithdrawMediaProvider {
            kind: orbist_protocol::MediaKind::Search,
        },
        LocalRequest::InvokeMediaProvider {
            kind: orbist_protocol::MediaKind::Search,
            effect: "q1".into(),
            prompt: "hello".into(),
        },
    ];
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in &requests {
            assert!(!allowed(role, request), "{role:?} {request:?}");
            assert!(!allowed(role, &request.clone().keyed("nested".into())));
        }
    }
}

#[test]
fn remote_roles_cannot_manage_integrations_heavy_or_service() {
    let requests = [
        LocalRequest::EnableIntegration {
            name: "demo".into(),
            enabled: true,
        },
        LocalRequest::EnableAction {
            name: "demo".into(),
            action: "run".into(),
            enabled: true,
        },
        LocalRequest::RemoveIntegration {
            name: "demo".into(),
        },
        LocalRequest::CheckProcess {
            pid: 1,
            scope: "demo".into(),
        },
        LocalRequest::SetHeavyConfig {
            allowlist: vec!["cargo".into()],
            pre_hook: None,
            post_hook: None,
        },
        LocalRequest::RunHeavy {
            task: "t".into(),
            command: "cargo test".into(),
            effect: None,
        },
        LocalRequest::ServiceReport,
        LocalRequest::RunServiceAction {
            action: "restart".into(),
            confirmed: true,
        },
    ];
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in &requests {
            assert!(!allowed(role, request), "{role:?} {request:?}");
            assert!(!allowed(role, &request.clone().keyed("nested".into())));
        }
    }
}

#[test]
fn remote_roles_cannot_refresh_quota_or_access_local_routing() {
    for request in [
        LocalRequest::MachinePolicy {
            node: None,
            update: Some(serde_json::json!({})),
        },
        LocalRequest::Tool {
            agent: "global".into(),
            name: "project".into(),
            arguments: serde_json::json!({"action":"create"}),
        },
        LocalRequest::SetRunLimits {
            task: None,
            limits: serde_json::json!({}),
        },
        LocalRequest::ContextUsage,
        LocalRequest::SetRoutingMode {
            mode: "Active".into(),
        },
        LocalRequest::ForgetDesktop {
            fingerprint: "desk".into(),
        },
        LocalRequest::ChangeAccount {
            identity: "account".into(),
            change: orbist_protocol::AccountAction::Pause,
        },
        LocalRequest::SetProviderMode {
            provider: "Claude".into(),
            one_active: true,
        },
        LocalRequest::DecideRoute {
            task: "test".into(),
        },
        LocalRequest::RefreshQuota,
        LocalRequest::PinNote {
            note: orbist_protocol::PinnedNoteView {
                id: "note-1".into(),
                task: "t1".into(),
                mate: "global".into(),
                title: "Summary".into(),
                summary: "Done".into(),
                links: Vec::new(),
                files: Vec::new(),
                pr: None,
            },
        },
        LocalRequest::UnpinNote {
            id: "note-1".into(),
        },
        LocalRequest::ApproveAlways {
            approval: "t1/approval/0".into(),
        },
    ] {
        for role in [
            Role::Worker,
            Role::Standby,
            Role::Phone,
            Role::Witness,
            Role::Coordinator,
        ] {
            assert!(!allowed(role, &request), "{role:?} {request:?}");
            assert!(!allowed(role, &request.clone().keyed("nested".into())));
        }
    }
}

#[test]
fn remote_roles_cannot_move_home_take_over_or_appoint_voters() {
    let requests = [
        LocalRequest::StartHomeMove {
            target: "standby".into(),
        },
        LocalRequest::CancelHomeMove {
            id: "move-1".into(),
        },
        LocalRequest::RetryHomeMove {
            id: "move-1".into(),
        },
        LocalRequest::ManualTakeover { confirmed: true },
        LocalRequest::PlannedTakeover {
            target: "standby".into(),
        },
        LocalRequest::AppointStandby {
            node: "standby".into(),
        },
        LocalRequest::AppointWitness {
            node: "witness".into(),
        },
        LocalRequest::SetPhoneApprover {
            pin: "mobile".into(),
            enabled: true,
        },
    ];
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in &requests {
            assert!(!allowed(role, request));
            assert!(!allowed(role, &request.clone().keyed("wire".into())));
        }
    }
}

#[test]
fn remote_roles_cannot_authorize_edit_settings_or_import_home() {
    let view = orbist_protocol::cloud::CloudView::default();
    let requests = [
        LocalRequest::AuthorizeDevice {
            name: "studio".into(),
            profile: orbist_protocol::cloud::Profile::Worker,
            address: None,
            fingerprint: None,
        },
        LocalRequest::CancelPairing {
            offer_id: "offer-1".into(),
        },
        LocalRequest::RevokePairing {
            target: "studio".into(),
        },
        LocalRequest::EditMachineSetting {
            node: "studio".into(),
            key: "Harness".into(),
            value: "codex".into(),
        },
        LocalRequest::ResolveSettingConflict {
            node: "studio".into(),
            key: "Harness".into(),
            keep_ours: true,
        },
        LocalRequest::SetStandaloneHomes {
            node: "local".into(),
            enabled: true,
        },
        LocalRequest::PreviewImportHome {
            source: "/tmp/home".into(),
            local: false,
        },
        LocalRequest::ImportHome {
            source: "/tmp/home".into(),
            destination: "/tmp/dest".into(),
            local: false,
            acknowledge: true,
            open_pr: false,
        },
        LocalRequest::CorrectInventory {
            device: view.workspace,
            item: view.workspace,
            value: "hx".into(),
        },
        LocalRequest::SetInventoryPush {
            device: view.workspace,
            opt_in: true,
        },
    ];
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in &requests {
            assert!(!allowed(role, request), "{role:?} {request:?}");
            assert!(!allowed(role, &request.clone().keyed("nested".into())));
        }
        assert_eq!(
            allowed(role, &LocalRequest::DiscoverDevices),
            role.access() == Access::Work
        );
        assert_eq!(
            allowed(
                role,
                &LocalRequest::MachineConfiguration {
                    node: "studio".into()
                }
            ),
            role.access() == Access::Work
        );
    }
}

#[test]
fn remote_wire_cannot_invoke_developer_diagnostics() {
    let requests = [
        LocalRequest::StartFreeze {
            threshold_ms: 250,
            limit: 16,
        },
        LocalRequest::StopFreeze,
        LocalRequest::ExportCorpus {
            path: "/tmp/corpus.json".to_owned(),
        },
    ];
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for request in &requests {
            assert!(!allowed(role, request));
            assert!(!allowed(role, &request.clone().keyed("wire".into())));
        }
    }
}

#[test]
fn settings_reads_require_work_and_frames_cannot_forward_secrets_or_targets()
-> serde_json::Result<()> {
    use orbist_protocol::control::{SettingKey, SettingValue};
    orbist_trace::skip!("Gate matrix uses synthetic requests");
    let saved: orbist_protocol::control::DeviceSettings =
        serde_json::from_value(serde_json::json!({
            "desired": 3, "applied": 2, "failed": false,
            "values": {"preset": "background", "cap": "two"},
            "installed": {"preset": "balanced", "cap": "one"}
        }))?;
    assert_eq!(saved.agent_cap(), Some(1));
    assert_eq!(saved.values[&SettingKey::Preset], SettingValue::Background);
    assert!(saved.pending());
    let request = LocalRequest::DeviceConfig { device: None };
    let edit = LocalRequest::SetDeviceSetting {
        device: Some(orbist_protocol::NodeKey("studio".into())),
        key: SettingKey::Preset,
        value: SettingValue::Balanced,
        base_revision: 0,
    };
    for role in [
        Role::Worker,
        Role::Standby,
        Role::Phone,
        Role::Witness,
        Role::Coordinator,
    ] {
        for key in [
            SettingKey::Routing,
            SettingKey::Permission,
            SettingKey::Mcp,
            SettingKey::Diagnostics,
            SettingKey::Reference,
        ] {
            for value in key.choices().iter().copied().chain([SettingValue::Two]) {
                let frame = LocalRequest::SetDeviceSetting {
                    device: None,
                    key,
                    value,
                    base_revision: 0,
                };
                assert_eq!(
                    allowed(role, &frame),
                    role.access() == Access::Work && value != SettingValue::Two
                );
            }
        }
        for frame in [&request, &edit] {
            assert_eq!(allowed(role, frame), role.access() == Access::Work);
            assert_eq!(
                allowed(role, &frame.clone().keyed("wire".into())),
                role.access() == Access::Work
            );
        }
    }
    let mut wire = serde_json::to_value(&edit)?;
    wire["body"]["key"] = serde_json::json!("credential");
    assert!(serde_json::from_value::<LocalRequest>(wire).is_err());
    for key in [
        "credential",
        "routing",
        "integrations",
        "vault_reference",
        "panels",
        "observe",
        "project_isolation",
    ] {
        assert!(serde_json::from_value::<SettingKey>(serde_json::json!(key)).is_err());
    }
    assert!(serde_json::from_str::<SettingValue>(r#""secret-token""#).is_err());
    assert!(
        serde_json::from_str::<orbist_protocol::DeviceControl>(
            r#"{"configure":{"values":{},"device":"other"}}"#
        )
        .is_err()
    );
    Ok(())
}
