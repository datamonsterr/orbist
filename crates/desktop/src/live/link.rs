mod trace;

use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(windows)]
use interprocess::ConnectWaitMode;
use orbist_domain::projects::NavigationTarget;
use orbist_fleet::{Durable, ReplicaError};
use orbist_protocol::{LocalReply, LocalRequest, LocalView};
use orbist_store::{Change, Record, Scope};
use orbist_system1::{Scope as System1Scope, Snapshot as System1Snapshot};

#[cfg(windows)]
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::outbox::Outbox;

#[cfg(unix)]
pub(super) const SOCKET: &str = "local.sock";
#[cfg(windows)]
pub(super) const SOCKET: &str = "local.pipe";

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type AsyncStream = interprocess::os::windows::named_pipe::tokio::DuplexPipeStream<
    interprocess::os::windows::named_pipe::pipe_mode::Bytes,
>;
#[cfg(windows)]
type Stream = interprocess::os::windows::named_pipe::DuplexPipeStream<
    interprocess::os::windows::named_pipe::pipe_mode::Bytes,
>;

#[cfg(unix)]
fn connect(socket: &Path) -> io::Result<Stream> {
    orbist_trace::skip!(
        "callers record desktop.request_failed, desktop.sync_failed, or desktop.service_restarting without exposing the local socket path"
    );
    Stream::connect(socket)
}

#[cfg(windows)]
fn connect(socket: &Path) -> io::Result<Stream> {
    orbist_trace::skip!(
        "callers record desktop.request_failed, desktop.sync_failed, or desktop.service_restarting without exposing the local pipe path"
    );
    let name = std::fs::read_to_string(socket)?;
    Stream::connect_by_path(name.trim())
}

#[cfg(unix)]
fn set_timeouts(stream: &Stream, timeout: Duration) -> io::Result<()> {
    orbist_trace::skip!("call propagates timeout errors to Worker::request and Worker::step");
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))
}

const PATIENCE: Duration = Duration::from_secs(35);
const TICK: Duration = Duration::from_secs(2);
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
const DRAIN: Duration = Duration::from_millis(500);
const TRIES: u32 = 5;
const LINGER: Duration = Duration::from_secs(5);
const PROBE: Duration = Duration::from_secs(2);
const TAILSCALE_POLL: Duration = Duration::from_secs(5);
const TAILSCALE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum TailscaleProbe {
    Up(String),
    SignedOut,
    Missing,
    Unreadable,
    #[default]
    Pending,
}

pub(crate) fn probe_from_status(
    result: Result<orbist_net::LocalStatus, orbist_net::LocalApiError>,
) -> TailscaleProbe {
    orbist_trace::skip!("Pure mapping; the probe thread records state changes");
    match result {
        Ok(status) => TailscaleProbe::Up(status.address.to_string()),
        Err(orbist_net::LocalApiError::NoAddress | orbist_net::LocalApiError::NoTailnet) => {
            TailscaleProbe::SignedOut
        }
        Err(orbist_net::LocalApiError::Io(error))
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            TailscaleProbe::Missing
        }
        Err(_) => TailscaleProbe::Unreadable,
    }
}

#[cfg(target_os = "macos")]
fn gui_state_present() -> bool {
    orbist_trace::skip!("Filesystem check inside the polled probe");
    std::path::Path::new("/Library/Tailscale").is_dir()
}

#[cfg(not(target_os = "macos"))]
fn gui_state_present() -> bool {
    orbist_trace::skip!("Only macOS GUI builds keep LocalAPI credentials outside a socket");
    false
}

fn probe_system_tailscale(runtime: &tokio::runtime::Runtime) -> TailscaleProbe {
    orbist_trace::skip!("Polled every 5s; spawn_tailscale_probe records state changes");
    let Some(socket) = orbist_net::system_socket() else {
        return if gui_state_present() {
            TailscaleProbe::Unreadable
        } else {
            TailscaleProbe::Missing
        };
    };
    let api = orbist_net::LocalApi::new(socket);
    runtime.block_on(async {
        match tokio::time::timeout(TAILSCALE_TIMEOUT, api.status()).await {
            Ok(result) => probe_from_status(result),
            Err(_) => TailscaleProbe::Missing,
        }
    })
}

fn spawn_tailscale_probe(mirror: Arc<Mutex<Mirror>>, stop: Receiver<()>) {
    thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        loop {
            let probe = probe_system_tailscale(&runtime);
            {
                let mut guard = held(&mirror);
                if guard.tailscale != probe {
                    let state = match &probe {
                        TailscaleProbe::Up(_) => "up",
                        TailscaleProbe::SignedOut => "signed_out",
                        TailscaleProbe::Missing => "missing",
                        TailscaleProbe::Unreadable => "unreadable",
                        TailscaleProbe::Pending => "pending",
                    };
                    orbist_trace::event!("desktop.tailscale_probe", "state": state);
                    guard.tailscale = probe;
                    guard.version += 1;
                }
            }
            match stop.recv_timeout(TAILSCALE_POLL) {
                Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    });
}

pub struct Found {
    pub directory: PathBuf,
    pub fallback: Option<String>,
    pub remote: bool,
}

pub type Start = Box<dyn FnMut() -> anyhow::Result<Found> + Send>;

#[derive(Clone, Copy, Default, PartialEq, Eq, strum_macros::AsRefStr)]
#[strum(serialize_all = "snake_case")]
pub(super) enum State {
    #[default]
    Connecting,
    Restarting,
    Connected,
    Lost,
}

#[derive(Clone)]
pub(super) struct Failure {
    pub error: String,
    pub draft: Option<(String, String)>,
    pub kept: Option<String>,
}

#[derive(Default)]
pub(super) struct Mirror {
    pub view: Option<LocalView>,
    records: Vec<(Scope, Vec<Record>)>,
    wanted: Vec<Scope>,
    pub system1_scope: Option<System1Scope>,
    pub system1: Option<System1Snapshot>,
    pub state: State,
    pub fallback: Option<String>,
    pub remote: bool,
    pub refused: Option<String>,
    pub failures: Vec<Failure>,
    pub version: u64,
    pub invite: Option<(String, u64)>,
    minutes: Option<u64>,
    pub tailscale: TailscaleProbe,
}

impl Mirror {
    fn transition(&mut self, state: State) {
        if self.state != state {
            orbist_trace::event!("desktop.connection_changed", "from": self.state.as_ref(),
                "state": state.as_ref(), "remote": self.remote, "fallback": self.fallback.is_some());
            self.state = state;
        }
    }
}

fn held(mirror: &Mutex<Mirror>) -> MutexGuard<'_, Mirror> {
    mirror.lock().unwrap_or_else(PoisonError::into_inner)
}

fn frame(request: &LocalRequest) -> io::Result<Vec<u8>> {
    orbist_trace::skip!("callers propagate framing errors to Worker::request and Worker::step");
    let body = serde_json::to_vec(request)?;
    let length = u32::try_from(body.len()).map_err(io::Error::other)?;
    let mut frame = length.to_be_bytes().to_vec();
    frame.extend_from_slice(&body);
    Ok(frame)
}

fn decode(body: &[u8]) -> io::Result<LocalReply> {
    orbist_trace::skip!("callers propagate decode errors to Worker::request and Worker::step");
    Ok(serde_json::from_slice(body)?)
}

fn send(stream: &mut Stream, request: &LocalRequest) -> io::Result<()> {
    orbist_trace::skip!("callers propagate write errors to Worker::request and Worker::step");
    stream.write_all(&frame(request)?)
}

fn receive(stream: &mut Stream) -> io::Result<LocalReply> {
    orbist_trace::skip!("callers propagate read errors to Worker::request and Worker::step");
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u64::from(u32::from_be_bytes(length));
    let mut body = Vec::new();
    stream.take(length).read_to_end(&mut body)?;
    decode(&body)
}

fn call(socket: &Path, request: &LocalRequest) -> io::Result<LocalReply> {
    orbist_trace::skip!(
        "Worker::request records desktop.request_failed and Worker::step records desktop.sync_failed"
    );
    exchange(socket, request, PATIENCE)
}

#[cfg(unix)]
fn exchange(socket: &Path, request: &LocalRequest, patience: Duration) -> io::Result<LocalReply> {
    orbist_trace::skip!("call propagates timeout errors to Worker::request and Worker::step");
    let mut stream = connect(socket)?;
    set_timeouts(&stream, patience)?;
    send(&mut stream, request)?;
    receive(&mut stream)
}

#[cfg(windows)]
fn exchange(socket: &Path, request: &LocalRequest, patience: Duration) -> io::Result<LocalReply> {
    orbist_trace::skip!("call propagates timeout errors to Worker::request and Worker::step");
    let frame = frame(request)?;
    within(patience, async {
        let mut stream = open(socket, patience).await?;
        stream.write_all(&frame).await?;
        let mut length = [0; 4];
        stream.read_exact(&mut length).await?;
        let mut body = Vec::new();
        (&mut *stream)
            .take(u64::from(u32::from_be_bytes(length)))
            .read_to_end(&mut body)
            .await?;
        decode(&body)
    })
}

#[cfg(windows)]
struct Settled(AsyncStream);

#[cfg(windows)]
impl std::ops::Deref for Settled {
    type Target = AsyncStream;

    fn deref(&self) -> &AsyncStream {
        orbist_trace::skip!("accessor with no failure path");
        &self.0
    }
}

#[cfg(windows)]
impl std::ops::DerefMut for Settled {
    fn deref_mut(&mut self) -> &mut AsyncStream {
        orbist_trace::skip!("accessor with no failure path");
        &mut self.0
    }
}

#[cfg(windows)]
impl Drop for Settled {
    fn drop(&mut self) {
        orbist_trace::skip!(
            "abandoned calls are reported by their callers; unflushed bytes are discarded so the pipe handle is not parked in the linger pool"
        );
        self.0.assume_flushed();
    }
}

#[cfg(windows)]
async fn open(socket: &Path, patience: Duration) -> io::Result<Settled> {
    orbist_trace::skip!("callers propagate connect errors to Worker::request and Worker::step");
    let name = std::fs::read_to_string(socket)?;
    AsyncStream::connect_by_path_with_wait_mode(name.trim(), ConnectWaitMode::Timeout(patience))
        .await
        .map(Settled)
}

#[cfg(windows)]
fn within<T>(
    patience: Duration,
    work: impl std::future::Future<Output = io::Result<T>>,
) -> io::Result<T> {
    orbist_trace::skip!("callers propagate timeout errors to Worker::request and Worker::step");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;
    let outcome = runtime.block_on(async {
        tokio::time::timeout(patience, work)
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
    });
    runtime.shutdown_background();
    outcome
}

#[cfg(unix)]
fn shutdown(socket: &Path, patience: Duration) -> bool {
    orbist_trace::skip!("stop falls back to probing the socket until it disappears");
    let Ok(mut stream) = connect(socket) else {
        return false;
    };
    stream.set_read_timeout(Some(patience)).ok();
    if send(&mut stream, &LocalRequest::Shutdown).is_ok() {
        stream.read_to_end(&mut Vec::new()).ok();
    }
    true
}

#[cfg(windows)]
fn shutdown(socket: &Path, patience: Duration) -> bool {
    orbist_trace::skip!("stop falls back to probing the pipe until it disappears");
    let Ok(frame) = frame(&LocalRequest::Shutdown) else {
        return false;
    };
    within(patience, async {
        let Ok(mut stream) = open(socket, patience).await else {
            return Ok(false);
        };
        if stream.write_all(&frame).await.is_ok() {
            stream.read_to_end(&mut Vec::new()).await.ok();
        }
        Ok(true)
    })
    .unwrap_or(true)
}

#[cfg(unix)]
fn reachable(socket: &Path, _patience: Duration) -> bool {
    orbist_trace::skip!("callers record desktop.connect_failed or finish stopping");
    connect(socket).is_ok()
}

#[cfg(windows)]
fn reachable(socket: &Path, patience: Duration) -> bool {
    orbist_trace::skip!("callers record desktop.connect_failed or finish stopping");
    within(patience, async { open(socket, patience).await.map(drop) }).is_ok()
}

pub(super) fn stop(socket: &Path) {
    orbist_trace::skip!(
        "Worker::restart and service shutdown callers record the restart lifecycle event"
    );
    stopped(socket, PATIENCE);
}

fn stopped(socket: &Path, patience: Duration) {
    orbist_trace::skip!(
        "Worker::restart and service shutdown callers record the restart lifecycle event"
    );
    if !shutdown(socket, patience) {
        return;
    }
    let deadline = Instant::now() + LINGER;
    while reachable(socket, PROBE) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
}

pub(super) fn answers(directory: &Path) -> bool {
    orbist_trace::skip!(
        "liveness probe whose failure is recorded by Worker::step as desktop.connect_failed"
    );
    reachable(&directory.join(SOCKET), PROBE)
}

fn drawn(view: Option<&LocalView>) -> Option<LocalView> {
    let mut view = view?.clone();
    view.selected = NavigationTarget::Global;
    view.mates.iter_mut().for_each(|mate| mate.draft = None);
    Some(view)
}

fn kept(records: &[(Scope, Vec<Record>)]) -> Vec<&Record> {
    records
        .iter()
        .flat_map(|(_, records)| records)
        .filter(|record| !record.key.starts_with("view/") && !record.key.starts_with("draft/"))
        .collect()
}

pub(super) fn minutes_left(expires: u64) -> Option<u64> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())?;
    Some(expires.saturating_sub(now).div_ceil(60_000)).filter(|minutes| *minutes > 0)
}

fn invited(reply: &serde_json::Value) -> Option<(String, u64)> {
    Some((
        reply["link"].as_str()?.to_owned(),
        reply["expires"].as_u64()?,
    ))
}

fn queue(outbox: &Mutex<Outbox>) -> MutexGuard<'_, Outbox> {
    outbox.lock().unwrap_or_else(PoisonError::into_inner)
}

enum Job {
    Changed,
    Retry,
    Rejoin(PathBuf),
    Request(LocalRequest, Sender<Result<LocalReply, String>>),
    Settle(Sender<()>),
    Stop(Sender<()>),
}

struct Worker {
    mirror: Arc<Mutex<Mirror>>,
    jobs: Receiver<Job>,
    sender: Sender<Job>,
    start: Start,
    outbox: Arc<Mutex<Outbox>>,
    tries: u32,
    socket: Option<PathBuf>,
    trace: Option<trace::Subscription>,
    wait: Duration,
}

impl Worker {
    fn run(mut self) {
        orbist_trace::event!("desktop.link_started");
        let mut pause = Duration::ZERO;
        loop {
            match self.jobs.recv_timeout(pause) {
                Ok(Job::Retry) => self.restart(),
                Ok(Job::Rejoin(own)) => {
                    if self
                        .socket
                        .as_ref()
                        .is_some_and(|socket| socket.parent() != Some(&own))
                    {
                        self.disconnect();
                    }
                    self.restart();
                }
                Ok(Job::Request(request, done)) => {
                    let result = self.request(&request);
                    done.send(result).ok();
                    continue;
                }
                Ok(Job::Settle(done)) => {
                    pause = self.step();
                    done.send(()).ok();
                    continue;
                }
                Ok(Job::Stop(done)) => {
                    self.trace = None;
                    done.send(()).ok();
                    return;
                }
                Ok(Job::Changed) => {
                    pause = Duration::ZERO;
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.trace = None;
                    return;
                }
            }
            pause = self.step();
        }
    }

    fn request(&mut self, request: &LocalRequest) -> Result<LocalReply, String> {
        let Some(socket) = self.socket.clone() else {
            return Err(tr!("The Orbist service is not connected").to_owned());
        };
        match call(&socket, request) {
            Ok(LocalReply::Refused { reason }) => Err(reason),
            Ok(LocalReply::System1(snapshot) | LocalReply::System1Conflict(snapshot))
                if matches!(request, LocalRequest::EditSystem1 { .. }) =>
            {
                let mut mirror = held(&self.mirror);
                mirror.system1 = Some(snapshot);
                mirror.version += 1;
                Ok(LocalReply::Done)
            }
            Ok(_) if matches!(request, LocalRequest::EditSystem1 { .. }) => {
                Err(tr!("The Orbist service sent an unexpected reply").to_owned())
            }
            Ok(reply) => {
                if matches!(request, LocalRequest::Keyed { .. }) {
                    self.sync().map_err(|error| error.to_string())?;
                }
                Ok(reply)
            }
            Err(error) => {
                orbist_trace::event!("desktop.request_failed", "error": error.kind().to_string());
                self.disconnect();
                let mut mirror = held(&self.mirror);
                if mirror.state != State::Lost {
                    mirror.transition(State::Lost);
                    mirror.version += 1;
                }
                Err(error.to_string())
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        let Some(socket) = self.socket.clone() else {
            return Ok(());
        };
        loop {
            let Some(next) = queue(&self.outbox).first() else {
                return Ok(());
            };
            let mut given_up = false;
            let error = match call(&socket, &next.sent()) {
                Ok(LocalReply::Refused { reason }) => Some(reason),
                Ok(LocalReply::Output(output)) if next.request == LocalRequest::InvitePhone => {
                    let mut mirror = held(&self.mirror);
                    mirror.invite = invited(&output);
                    mirror.version += 1;
                    None
                }
                Ok(_) => None,
                Err(error) => {
                    self.tries += 1;
                    if self.tries < TRIES {
                        return Err(error);
                    }
                    given_up = !matches!(next.request, LocalRequest::Select { .. });
                    Some(error.to_string())
                }
            };
            self.tries = 0;
            let refused_words = error.is_some() && next.draft.is_some();
            if given_up || refused_words {
                queue(&self.outbox).mark(&next.key, true);
            } else {
                queue(&self.outbox).remove(&next.key);
            }
            if let Some(error) = error {
                eprintln!("The Orbist service refused a request: {error}");
                let mut mirror = held(&self.mirror);
                mirror.failures.push(Failure {
                    error,
                    draft: next.draft,
                    kept: (refused_words && !given_up).then_some(next.key),
                });
                mirror.version += 1;
            }
        }
    }

    fn disconnect(&mut self) {
        orbist_trace::skip!("Dropping the subscription records trace.link.detached");
        self.trace = None;
        self.socket = None;
    }

    fn restart(&mut self) {
        orbist_trace::event!("desktop.service_restarting");
        self.trace = None;
        if let Some(socket) = self.socket.take() {
            stop(&socket);
        }
        let mut mirror = held(&self.mirror);
        mirror.state = State::Restarting;
        mirror.fallback = None;
        mirror.remote = false;
        mirror.version += 1;
    }

    fn step(&mut self) -> Duration {
        if self.socket.is_none() {
            match (self.start)() {
                Ok(found) => {
                    let socket = found.directory.join(SOCKET);
                    self.watch(socket.clone());
                    self.trace = trace::attach(&socket);
                    self.socket = Some(socket);
                    let mut mirror = held(&self.mirror);
                    mirror.fallback = found.fallback;
                    mirror.remote = found.remote;
                    mirror.refused = None;
                    mirror.version += 1;
                }
                Err(error) => {
                    orbist_trace::event!("desktop.connect_failed", "retry_ms": self.wait.as_millis());
                    eprintln!("Cannot reach the Orbist service: {error:#}");
                    let mut mirror = held(&self.mirror);
                    mirror.refused = Some(format!("{error:#}"));
                    mirror.version += 1;
                    drop(mirror);
                    return self.back_off();
                }
            }
        }
        match self.flush().and_then(|()| self.sync()) {
            Ok(()) => {
                self.wait = FIRST_WAIT;
                TICK
            }
            Err(error) => {
                orbist_trace::event!("desktop.sync_failed", "error": error.kind().to_string(),
                    "retry_ms": self.wait.as_millis());
                eprintln!("Lost the Orbist service: {error}");
                self.disconnect();
                let mut mirror = held(&self.mirror);
                if mirror.state != State::Lost {
                    mirror.transition(State::Lost);
                    mirror.version += 1;
                }
                drop(mirror);
                self.back_off()
            }
        }
    }

    fn back_off(&mut self) -> Duration {
        let wait = self.wait;
        self.wait = (wait * 2).min(LONGEST_WAIT);
        wait
    }

    fn sync(&self) -> io::Result<()> {
        orbist_trace::skip!(
            "Initial snapshot and subsequent transitions already cover view changes"
        );
        let Some(socket) = &self.socket else {
            return Err(io::ErrorKind::NotConnected.into());
        };
        let LocalReply::View(view) = call(socket, &LocalRequest::View)? else {
            return Err(io::Error::other("the service sent no view"));
        };
        let (wanted, scope) = {
            let mirror = held(&self.mirror);
            (
                mirror.wanted.clone(),
                mirror
                    .system1_scope
                    .clone()
                    .unwrap_or_else(|| match view.selected {
                        NavigationTarget::Global => System1Scope::Computer {
                            machine: "This computer".to_owned(),
                        },
                        NavigationTarget::Project(id) => System1Scope::Project {
                            machine: "This computer".to_owned(),
                            project: id.0.to_string(),
                        },
                    }),
            )
        };
        let mut records = Vec::new();
        for scope in wanted {
            let name = serde_json::to_value(scope)?;
            let scope_name = name.as_str().unwrap_or_default().to_owned();
            let reply = call(socket, &LocalRequest::Records { scope: scope_name })?;
            let LocalReply::Records { records: found } = reply else {
                return Err(io::Error::other("the service sent no records"));
            };
            let found = found
                .into_iter()
                .map(serde_json::from_value)
                .collect::<Result<Vec<Record>, _>>()?;
            records.push((scope, found));
        }
        let system1 = match call(socket, &LocalRequest::ReadSystem1 { scope }) {
            Ok(LocalReply::System1(snapshot)) => Some(snapshot),
            _ => None,
        };
        let mut mirror = held(&self.mirror);
        let changed = mirror.state != State::Connected
            || drawn(mirror.view.as_ref()) != drawn(Some(&view))
            || kept(&mirror.records) != kept(&records)
            || mirror.system1 != system1;
        let minutes = mirror
            .invite
            .as_ref()
            .and_then(|(_, expires)| minutes_left(*expires));
        if mirror.minutes != minutes {
            mirror.minutes = minutes;
            mirror.version += 1;
        }
        if mirror.state != State::Connected && orbist_trace::enabled() {
            trace::snapshot(&view);
        }
        mirror.transition(State::Connected);
        mirror.view = Some(*view);
        mirror.records = records;
        mirror.system1 = system1;
        if changed {
            mirror.version += 1;
        }
        Ok(())
    }

    fn watch(&self, socket: PathBuf) {
        orbist_trace::skip!(
            "watch notifications wake Worker::step, which records desktop.connection_changed and desktop.sync_failed"
        );
        let sender = self.sender.clone();
        thread::spawn(move || {
            let watched = connect(&socket).and_then(|mut stream| {
                send(&mut stream, &LocalRequest::Watch)?;
                loop {
                    receive(&mut stream)?;
                    if sender.send(Job::Changed).is_err() {
                        return Ok(());
                    }
                }
            });
            if watched.is_err() {
                sender.send(Job::Changed).ok();
            }
        });
    }
}

#[derive(Clone)]
pub(super) struct Records(Arc<Mutex<Mirror>>);

impl Durable for Records {
    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        let mut mirror = held(&self.0);
        if !mirror.wanted.contains(&scope) {
            mirror.wanted.push(scope);
        }
        Ok(mirror
            .records
            .iter()
            .find(|(known, _)| *known == scope)
            .map_or_else(Vec::new, |(_, records)| records.clone()))
    }

    fn record(&mut self, _changes: &[Change]) -> Result<(), ReplicaError> {
        Err(ReplicaError::Unreplicated)
    }
}

pub(super) struct Link {
    mirror: Arc<Mutex<Mirror>>,
    outbox: Arc<Mutex<Outbox>>,
    jobs: Sender<Job>,
    stop_tailscale: Sender<()>,
}

impl Link {
    pub(super) fn new(start: Start, unsent: PathBuf) -> Self {
        orbist_trace::skip!("Worker::run records startup after the thread starts");
        let outbox = Arc::new(Mutex::new(Outbox::load(unsent)));
        let mirror = Arc::new(Mutex::new(Mirror {
            wanted: vec![Scope::Engine],
            ..Mirror::default()
        }));
        let (jobs, received) = channel();
        let (stop_tailscale, tailscale_stop) = channel();
        let worker = Worker {
            mirror: Arc::clone(&mirror),
            jobs: received,
            sender: jobs.clone(),
            start,
            outbox: Arc::clone(&outbox),
            tries: 0,
            socket: None,
            trace: None,
            wait: FIRST_WAIT,
        };
        thread::spawn(move || worker.run());
        spawn_tailscale_probe(Arc::clone(&mirror), tailscale_stop);
        Self {
            mirror,
            outbox,
            jobs,
            stop_tailscale,
        }
    }

    pub(super) fn mirror(&self) -> MutexGuard<'_, Mirror> {
        held(&self.mirror)
    }

    pub(super) fn records(&self) -> Records {
        Records(Arc::clone(&self.mirror))
    }

    pub(super) fn set_system1_scope(&self, scope: System1Scope) {
        held(&self.mirror).system1_scope = Some(scope);
        self.jobs.send(Job::Changed).ok();
    }

    pub(super) fn edit_system1(&self, request: LocalRequest) -> Result<(), String> {
        self.request(request).map(drop)
    }

    pub(super) fn request(&self, request: LocalRequest) -> Result<LocalReply, String> {
        if self.mirror().state != State::Connected {
            return Err(tr!("The Orbist service is not connected").to_owned());
        }
        let (done, reply) = channel();
        self.jobs
            .send(Job::Request(request, done))
            .map_err(|error| error.to_string())?;
        reply.recv().map_err(|error| error.to_string())?
    }

    pub(super) fn send(
        &self,
        request: LocalRequest,
        draft: Option<(String, String)>,
    ) -> Result<(), String> {
        if self.mirror().state != State::Connected {
            return Err(tr!("The Orbist service is not connected").to_owned());
        }
        queue(&self.outbox).push(request, draft);
        self.jobs
            .send(Job::Changed)
            .map_err(|error| error.to_string())
    }

    pub(super) fn unsent(&self) -> Option<(String, String)> {
        queue(&self.outbox)
            .failed()
            .map(|pending| (pending.words(), pending.key))
    }

    pub(super) fn resend(&self, key: &str) {
        queue(&self.outbox).mark(key, false);
        self.jobs.send(Job::Changed).ok();
    }

    pub(super) fn discard(&self, key: &str) {
        queue(&self.outbox).remove(key);
    }

    pub(super) fn rejoin(&self, own: PathBuf) {
        {
            let mut mirror = held(&self.mirror);
            mirror.state = State::Restarting;
            mirror.remote = false;
            mirror.version += 1;
        }
        self.jobs.send(Job::Rejoin(own)).ok();
    }

    pub(super) fn retry(&self) {
        self.jobs.send(Job::Retry).ok();
    }

    pub(super) fn settle(&self) {
        for _ in 0..2 {
            let (done, settled) = channel();
            if self.jobs.send(Job::Settle(done)).is_ok() {
                settled.recv().ok();
            }
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        orbist_trace::skip!("Stopping the worker detaches the trace subscription");
        self.stop_tailscale.send(()).ok();
        let (done, stopped) = channel();
        if self.jobs.send(Job::Stop(done)).is_ok() {
            stopped.recv_timeout(DRAIN).ok();
        }
        queue(&self.outbox).close();
    }
}

#[cfg(all(test, windows))]
mod tests;
