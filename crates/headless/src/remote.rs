use std::{
    collections::BTreeMap,
    fs, io,
    io::Write as _,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_fleet::Coordinator;
use orbist_net::{
    Connection, DeviceKey, Direct, KeyedTransport, MAX_FRAME_BYTES, NetError, Roster, Route,
    SshTunnel, Stream, Transport,
};
use orbist_protocol::{
    Access, DesktopRequest, LocalReply, LocalRequest, LocalView, NodeKey, PeerIdentity, Role,
    TailnetId,
};
use orbist_store::{Change, Record, Scope};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::{mpsc, oneshot, watch};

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

type Allowed = Arc<RwLock<BTreeMap<String, Role>>>;

#[derive(Serialize, Deserialize)]
struct Key {
    certificate: Vec<u8>,
    secret: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Desktop {
    role: Role,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Ssh {
    pub server: SocketAddr,
    pub user: String,
    pub key: PathBuf,
    pub host_key: String,
}

#[derive(Serialize, Deserialize)]
struct Joined {
    pin: String,
    addresses: Vec<SocketAddr>,
    ssh: Option<Ssh>,
}

fn key_path(directory: &Path) -> PathBuf {
    directory.join("remote").join("key.json")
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

pub(crate) fn join(directory: &Path, link: &str, ssh: Option<Ssh>) -> io::Result<()> {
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
    let joined = Joined {
        pin: pin.ok_or_else(|| io::Error::other("the home link has no key"))?,
        addresses,
        ssh,
    };
    if joined.addresses.is_empty() {
        return Err(io::Error::other("the home link has no address"));
    }
    fs::create_dir_all(directory)?;
    fs::write(joined_path(directory), serde_json::to_vec(&joined)?)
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
        let mut link = format!("{SCHEME}pin={}", self.pin);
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
        let transport = KeyedTransport::bind(Direct, identity, key, roster.clone(), listen)
            .await
            .map_err(io::Error::other)?;
        let desktops = Desktops {
            roster,
            roles: Allowed::default(),
            pin,
            addresses: phone::advertised(
                transport.local_address(),
                self.tailnet,
                phone::interfaces(),
            ),
        };
        for (fingerprint, role) in saved(home) {
            desktops.trust(&fingerprint, role);
        }
        println!("desktops {}", transport.local_address());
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

async fn desktop_session(
    connection: impl Connection,
    roles: Allowed,
    calls: mpsc::Sender<Call>,
    views: watch::Receiver<LocalView>,
) {
    orbist_trace::event!("desktop.connected");
    serve(connection, roles, calls, views).await;
    orbist_trace::event!("desktop.disconnected");
}

async fn serve(
    mut connection: impl Connection,
    roles: Allowed,
    calls: mpsc::Sender<Call>,
    mut views: watch::Receiver<LocalView>,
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
            orbist_trace::event!("desktop.refused", "role": role);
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

struct Remote {
    transport: KeyedTransport<Way>,
    home: PeerIdentity,
    addresses: Vec<SocketAddr>,
}

type Line = <KeyedTransport<Way> as Transport>::Connection;

impl Remote {
    async fn dial(&self) -> io::Result<Line> {
        let mut failed = io::Error::other("the home link has no address");
        for address in &self.addresses {
            match self.transport.connect(*address, &self.home).await {
                Ok(connection) => return Ok(connection),
                Err(error) => failed = io::Error::other(error),
            }
        }
        Err(failed)
    }

    async fn ask(&self, line: &mut Option<Line>, request: &LocalRequest) -> io::Result<LocalReply> {
        let connection = match line {
            Some(connection) => connection,
            None => line.insert(self.dial().await?),
        };
        send(connection, request).await?;
        receive(connection).await
    }

    async fn watch(&self, views: &watch::Sender<LocalView>) -> io::Result<()> {
        let mut connection = self.dial().await?;
        send(&mut connection, &LocalRequest::Watch).await?;
        while let LocalReply::View(view) = receive(&mut connection).await? {
            views.send_replace(*view);
        }
        Ok(())
    }
}

fn tunnel(ssh: Ssh) -> io::Result<SshTunnel> {
    let key = russh::keys::load_secret_key(&ssh.key, None).map_err(io::Error::other)?;
    Ok(SshTunnel::new(ssh.server, &ssh.user, key, ssh.host_key))
}

pub(crate) async fn proxy(directory: &Path) -> io::Result<()> {
    let joined: Joined = serde_json::from_slice(&fs::read(joined_path(directory))?)?;
    let key = device_key(directory)?;
    let own = key.fingerprint().map_err(io::Error::other)?;
    let roster = Roster::default();
    let home = keyed(&joined.pin, "home");
    roster.trust(joined.pin, home.clone());
    let way = Way::new(joined.ssh)?;
    let local_only = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let transport = KeyedTransport::bind(way, keyed(&own, "desktop"), key, roster, local_only)
        .await
        .map_err(io::Error::other)?;
    let remote = Arc::new(Remote {
        transport,
        home,
        addresses: joined.addresses,
    });
    let mut line = None;
    let first = remote.ask(&mut line, &LocalRequest::View).await;
    let LocalReply::View(view) = first.map_err(|error| {
        io::Error::other(format!("the home did not accept this computer: {error}"))
    })?
    else {
        return Err(io::Error::other("the home sent no view"));
    };
    let (views, latest) = watch::channel(*view);
    let mut calls = local::listen(directory, latest)?.1;
    let watching = Arc::clone(&remote);
    tokio::spawn(async move {
        loop {
            if let Err(error) = watching.watch(&views).await {
                eprintln!("remote: {error}");
            }
            tokio::time::sleep(RETRY).await;
        }
    });
    println!("listening {}", directory.display());
    while let Some((request, reply, caller)) = calls.recv().await {
        let op = crate::service::trace::begin(&caller, &request);
        if request == LocalRequest::Shutdown {
            crate::service::trace::finish(op, &LocalReply::Done);
            reply.send(LocalReply::Done).ok();
            tokio::time::sleep(Duration::from_millis(100)).await;
            break;
        }
        match remote.ask(&mut line, &request).await {
            Ok(answer) => {
                crate::service::trace::finish(op, &answer);
                reply.send(answer).ok();
            }
            Err(error) => {
                orbist_trace::event!("remote.unreachable", "error": error.kind().to_string());
                eprintln!("remote: {error}");
                line = None;
            }
        }
    }
    Ok(())
}

#[test]
fn remote_roles_cannot_inherit_local_cloud_authority() {
    use orbist_protocol::cloud::Id;
    use orbist_protocol::cloud::{Change, CloudView};
    let view = CloudView::default();
    let restore = LocalRequest::ConfirmRestore(Change::new(&view, Id::default()));
    let migrate = LocalRequest::ResumeMove(Change::new(&view, Id::default()));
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
        let status = LocalRequest::CloudStatus(Id::default());
        assert_eq!(allowed(role, &status), role.access() == Access::Work);
        assert!(allowed(role, &LocalRequest::DeviceHealth(Id::default())));
    }
}
