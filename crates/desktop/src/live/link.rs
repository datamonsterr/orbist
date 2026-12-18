mod trace;

use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(windows)]
use interprocess::ConnectWaitMode;
use orbist_domain::projects::NavigationTarget;
use orbist_fleet::{Durable, ReplicaError};
use orbist_protocol::{LocalReply, LocalRequest, LocalView, Refusal};
use orbist_remote::paths::{
    CLOCK_JUMP_THRESHOLD, PeerRetryOwner, ProbeAction, ProbeOutcome, WakeAction, WakeReason,
    detect_clock_jump, jitter_sample,
};
use orbist_store::{Change, Record, Scope};
use orbist_system1::{Scope as System1Scope, Snapshot as System1Snapshot};

use super::cards::CardProjection;
use crate::sources::SignIn;
#[cfg(windows)]
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::outbox::Outbox;

#[cfg(unix)]
pub(super) const SOCKET: &str = "local.sock";
#[cfg(windows)]
pub(super) const SOCKET: &str = "local.pipe";

#[cfg(unix)]
pub(super) fn socket_in(directory: &Path) -> PathBuf {
    orbist_trace::skip!("Pure path resolution; the service launch reports an unusable location");
    orbist_headless::local_socket(directory).unwrap_or_else(|_| directory.join(SOCKET))
}

#[cfg(windows)]
pub(super) fn socket_in(directory: &Path) -> PathBuf {
    orbist_trace::skip!("Pure path resolution on the named pipe");
    directory.join(SOCKET)
}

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
const LONGEST_WAIT: Duration = Duration::from_secs(30);
const WAKE_POLL_INTERVAL: Duration = Duration::from_secs(1);
const DRAIN: Duration = Duration::from_millis(500);
const TRIES: u32 = 5;
const LINGER: Duration = Duration::from_secs(5);
const EXIT: Duration = Duration::from_secs(15);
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ServiceKind {
    External,
    Remote,
    Started,
    Existing,
}

pub struct Found {
    pub directory: PathBuf,
    pub fallback: Option<String>,
    pub kind: ServiceKind,
}

pub type Start = Box<dyn FnMut() -> anyhow::Result<Found> + Send>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, strum_macros::AsRefStr)]
#[strum(serialize_all = "snake_case")]
pub(super) enum State {
    #[default]
    Connecting,
    Restarting,
    Connected,
    Lost,
    Moved,
}

#[derive(Clone)]
pub(super) struct Failure {
    pub error: String,
    pub draft: Option<(String, String)>,
    pub kept: Option<String>,
}

pub(super) struct Mirror {
    pub local_data: Option<PathBuf>,
    pub view: Option<LocalView>,
    pub cards: CardProjection,
    records: Vec<(Scope, Vec<Record>)>,
    wanted: Vec<Scope>,
    pub system1_scope: Option<System1Scope>,
    pub permissions: orbist_protocol::local::PermissionView,
    pub system1: Option<System1Snapshot>,
    pub state: State,
    pub moved_to: Option<String>,
    pub fallback: Option<String>,
    pub remote: bool,
    pub trace_notice: Option<(String, bool)>,
    pub refused: Option<String>,
    pub failures: Vec<Failure>,
    pub version: u64,
    pub starting: Option<String>,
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
    let patience = match request {
        LocalRequest::Keyed { request, .. }
            if matches!(request.as_ref(), LocalRequest::SignIn(_)) =>
        {
            Duration::from_secs(360)
        }
        _ => PATIENCE,
    };
    exchange(socket, request, patience)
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
    wait_for_exit(socket);
}

fn wait_for_exit(socket: &Path) {
    orbist_trace::skip!("Both shutdown paths record the restart before reconnecting");
    let deadline = Instant::now() + LINGER;
    while reachable(socket, PROBE) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
}

pub(super) fn answers(directory: &Path) -> bool {
    orbist_trace::skip!(
        "liveness probe whose failure is recorded by Worker::step as desktop.connect_failed"
    );
    reachable(&socket_in(directory), PROBE)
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

fn saved(mirror: &Mutex<Mirror>, result: io::Result<()>) -> Result<(), String> {
    result.map_err(|error| {
        orbist_trace::event!("desktop.outbox_failed", "kind": error.kind().to_string());
        let error = tr!("Cannot save unsent work: {error}", error = error);
        let mut mirror = held(mirror);
        mirror.failures.push(Failure {
            error: error.clone(),
            draft: None,
            kept: None,
        });
        mirror.version += 1;
        error
    })
}

fn queue(outbox: &Mutex<Outbox>) -> MutexGuard<'_, Outbox> {
    outbox.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(windows)]
fn probe(socket: &Path, _timeout: Duration) -> ProbeOutcome {
    orbist_trace::skip!(
        "A named pipe cannot bound a read on wake, so only test connection failure"
    );
    match connect(socket) {
        Ok(_) => ProbeOutcome::Inconclusive,
        Err(_) => ProbeOutcome::Dead,
    }
}

#[cfg(unix)]
fn probe(socket: &Path, timeout: Duration) -> ProbeOutcome {
    orbist_trace::skip!(
        "Short socket liveness probe whose Dead or Inconclusive result is acted on and traced by the caller"
    );
    let Ok(mut stream) = connect(socket) else {
        return ProbeOutcome::Dead;
    };
    if set_timeouts(&stream, timeout).is_err() || send(&mut stream, &LocalRequest::View).is_err() {
        return ProbeOutcome::Dead;
    }
    match receive(&mut stream) {
        Ok(_) => ProbeOutcome::Alive,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            ProbeOutcome::Inconclusive
        }
        Err(_) => ProbeOutcome::Dead,
    }
}

fn system_ms() -> u64 {
    orbist_trace::skip!("system_ms is a pure read over its arguments and records nothing");
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .unwrap_or_default()
}

struct Clock {
    origin: Instant,
    wall_ms: Box<dyn Fn() -> u64 + Send>,
    last_wall_ms: u64,
    last_mono: Instant,
}

impl Clock {
    fn new(wall_ms: Box<dyn Fn() -> u64 + Send>) -> Self {
        orbist_trace::skip!("Clock::new only builds an in-memory value and no transition happens");
        let now = Instant::now();
        Self {
            origin: now,
            last_wall_ms: wall_ms(),
            wall_ms,
            last_mono: now,
        }
    }

    fn mono_ms(&self) -> u64 {
        orbist_trace::skip!("Clock::mono_ms is a pure read over its arguments and records nothing");
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn wake(&mut self) -> Option<WakeReason> {
        orbist_trace::skip!("Clock::wake is a pure read over its arguments and records nothing");
        let wall = (self.wall_ms)();
        let now = Instant::now();
        let reason = detect_clock_jump(
            self.last_wall_ms,
            wall,
            now.saturating_duration_since(self.last_mono),
            CLOCK_JUMP_THRESHOLD,
        );
        self.last_wall_ms = wall;
        self.last_mono = now;
        reason
    }
}

enum Job {
    Changed,
    Watched(u64),
    TraceOff(u64),
    Retry,
    Rejoin(PathBuf),
    SignIn(SignIn),
    Request(LocalRequest, Sender<Result<LocalReply, String>>),
    Settle(Sender<()>),
    Stop(Sender<()>),
}

enum FlushOutcome {
    Done { sent: bool },
    Moved(Option<String>),
}

enum SyncOutcome {
    Connected,
    Moved(Option<String>),
}

#[derive(Debug, PartialEq, Eq)]
enum RefusalKind {
    Moved(Option<String>),
    Other,
}

fn classify_refusal(reason: &str) -> RefusalKind {
    orbist_trace::skip!("Pure refusal parsing helper; callers record desktop.home_moved");
    if let Some(leader) = reason.strip_prefix("not leader, current coordinator is ") {
        let leader = leader.trim();
        RefusalKind::Moved((!leader.is_empty()).then(|| leader.to_owned()))
    } else if reason == Refusal::StaleGeneration.to_string() {
        RefusalKind::Moved(None)
    } else {
        RefusalKind::Other
    }
}

fn moved_log(successor: Option<&str>) -> String {
    orbist_trace::skip!("Pure log formatting helper; callers record desktop.home_moved");
    successor.map_or_else(
        || "Home moved".to_owned(),
        |name| format!("Home moved to {name}"),
    )
}

struct Worker {
    mirror: Arc<Mutex<Mirror>>,
    jobs: Receiver<Job>,
    sender: Sender<Job>,
    start: Start,
    outbox: Arc<Mutex<Outbox>>,
    tries: u32,
    socket: Option<PathBuf>,
    watch_id: u64,
    retry: PeerRetryOwner,
    clock: Clock,
    jitter: fn() -> f64,
    owed: Option<Duration>,
    trace: Option<trace::Subscription>,
    kind: ServiceKind,
    checked_startup: bool,
    attempted: bool,
    proved_owned: bool,
    watching: Arc<AtomicUsize>,
    last_logged_error: Option<String>,
    logs: usize,
}

struct Watching(Arc<AtomicUsize>);

impl Watching {
    fn begin(counter: &Arc<AtomicUsize>) -> Self {
        orbist_trace::skip!("Counts this desktop's own watch streams for the restart check");
        counter.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(counter))
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        orbist_trace::skip!("Counts one fewer own watch stream for the restart check");
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Restart {
    Done,
    Busy,
    Unowned,
    Stuck,
}

fn released(directory: &Path, patience: Duration) -> bool {
    orbist_trace::skip!(
        "Polls until the old service has released its lock; callers record the outcome"
    );
    let lock = directory.join(orbist_headless::SERVICE_LOCK);
    let deadline = Instant::now() + patience;
    loop {
        match fs::OpenOptions::new().read(true).write(true).open(&lock) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
            Ok(file) if file.try_lock().is_ok() => return true,
            _ => {}
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

impl Worker {
    fn new(
        mirror: Arc<Mutex<Mirror>>,
        jobs: Receiver<Job>,
        sender: Sender<Job>,
        start: Start,
        outbox: Arc<Mutex<Outbox>>,
    ) -> Self {
        orbist_trace::skip!("Worker::new only builds an in-memory value and no transition happens");
        Self {
            mirror,
            jobs,
            sender,
            start,
            outbox,
            tries: 0,
            socket: None,
            watch_id: 0,
            retry: PeerRetryOwner::new(),
            clock: Clock::new(Box::new(system_ms)),
            jitter: jitter_sample,
            owed: None,
            trace: None,
            kind: ServiceKind::External,
            checked_startup: false,
            attempted: false,
            proved_owned: false,
            watching: Arc::default(),
            last_logged_error: None,
            logs: 0,
        }
    }

    fn log_once(&mut self, message: impl Into<String>) {
        orbist_trace::skip!(
            "Deduplicates repeated reconnect error logs while callers record transition events"
        );
        let message = message.into();
        if self.last_logged_error.as_deref() != Some(message.as_str()) {
            orbist_trace::err!("{message}");
            self.last_logged_error = Some(message);
            self.logs += 1;
        }
    }

    fn run(mut self) {
        orbist_trace::event!("desktop.link_started");
        let mut due = Instant::now();
        loop {
            let slice = due
                .saturating_duration_since(Instant::now())
                .min(WAKE_POLL_INTERVAL);
            match self.jobs.recv_timeout(slice) {
                Ok(Job::TraceOff(id)) => {
                    if self.socket.is_none() || self.watch_id != id {
                        continue;
                    }
                    self.trace_off();
                }
                Ok(Job::Retry) => self.restart(),
                Ok(Job::Rejoin(own)) => {
                    if self
                        .socket
                        .as_ref()
                        .is_some_and(|socket| socket.parent() != Some(&own))
                    {
                        self.disconnect();
                    }
                    self.retry = PeerRetryOwner::new();
                    self.restart();
                }
                Ok(Job::SignIn(request)) => {
                    let starting = matches!(request, SignIn::Start { .. });
                    let result = self.sign_in(request);
                    due = Instant::now() + self.owed.take().unwrap_or_else(|| self.step());
                    let mut mirror = held(&self.mirror);
                    if starting {
                        mirror.starting = None;
                    }
                    if let Err(error) = result {
                        mirror.failures.push(Failure {
                            error,
                            draft: None,
                            kept: None,
                        });
                    }
                    mirror.version += 1;
                    continue;
                }
                Ok(Job::Request(request, done)) => {
                    let result = self.request(&request);
                    done.send(result).ok();
                    if let Some(wait) = self.owed.take() {
                        due = Instant::now() + wait;
                    }
                    continue;
                }
                Ok(Job::Settle(done)) => {
                    due = Instant::now() + self.step();
                    done.send(()).ok();
                    continue;
                }
                Ok(Job::Stop(done)) => {
                    self.trace = None;
                    done.send(()).ok();
                    return;
                }
                Ok(Job::Changed) => {
                    if self.socket.is_some() {
                        due = Instant::now();
                    }
                    continue;
                }
                Ok(Job::Watched(id)) => {
                    if self.socket.is_some() && self.watch_id == id {
                        due = Instant::now();
                    }
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(wait) = self.on_tick() {
                        due = Instant::now() + wait;
                    }
                    if Instant::now() < due {
                        continue;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.trace = None;
                    return;
                }
            }
            due = Instant::now() + self.step();
        }
    }

    fn lost(&mut self) -> Duration {
        orbist_trace::skip!("The retry owner records failed dials and service disconnects");
        let now = self.clock.mono_ms();
        let decision = if self.socket.is_some() || self.retry.is_connected() {
            self.retry.on_disconnected(now, (self.jitter)())
        } else {
            self.retry.on_dial_failure((self.jitter)())
        };
        decision.delay.min(LONGEST_WAIT)
    }

    fn mark_lost(&mut self) {
        orbist_trace::event!("desktop.link_lost");
        self.disconnect();
        let mut mirror = held(&self.mirror);
        mirror.cards.disconnected();
        mirror.moved_to = None;
        if mirror.state != State::Lost {
            mirror.transition(State::Lost);
            mirror.version += 1;
        }
    }

    fn mark_moved(&mut self, successor: Option<String>, wait: Duration) {
        orbist_trace::event!(
            "desktop.home_moved",
            "successor": successor.as_deref().unwrap_or(""),
            "retry_ms": wait.as_millis()
        );
        self.log_once(moved_log(successor.as_deref()));
        self.disconnect();
        let mut mirror = held(&self.mirror);
        mirror.cards.disconnected();
        let changed = mirror.state != State::Moved || mirror.moved_to != successor;
        mirror.transition(State::Moved);
        mirror.moved_to = successor;
        if changed {
            mirror.version += 1;
        }
    }

    fn on_tick(&mut self) -> Option<Duration> {
        orbist_trace::skip!(
            "Frequent link tick that only schedules probes; probe results drive the traced transitions"
        );
        let reason = self.clock.wake()?;
        let now = self.clock.mono_ms();
        match self.retry.on_wake(reason, true, now) {
            WakeAction::Ignore => None,
            WakeAction::RetryNow => Some(Duration::ZERO),
            WakeAction::ProbePath { timeout } => {
                let outcome = match &self.socket {
                    Some(socket) => probe(socket, timeout),
                    None => ProbeOutcome::Dead,
                };
                let now = self.clock.mono_ms();
                match self.retry.on_probe_result(now, outcome, (self.jitter)()) {
                    ProbeAction::KeepPath => None,
                    ProbeAction::ReplacePath(decision) => {
                        self.mark_lost();
                        Some(decision.delay.min(LONGEST_WAIT))
                    }
                }
            }
        }
    }

    fn sign_in(&mut self, action: SignIn) -> Result<LocalReply, String> {
        orbist_trace::skip!("Sign-in dispatch carries private one-time codes");
        if held(&self.mirror).remote
            && !matches!(
                &action,
                SignIn::Start { device: true, .. } | SignIn::Cancel(_)
            )
        {
            return Err(tr!("Only device sign-in is available over this connection.").to_owned());
        }
        let request = match action {
            SignIn::Start {
                provider,
                device,
                replace,
            } => {
                if let Some(session) = replace {
                    self.request(&LocalRequest::CancelAccountSignIn { session })?;
                }
                LocalRequest::StartAccountSignIn { provider, device }
            }
            SignIn::Submit(session, code) => LocalRequest::AccountSignInCode { session, code },
            SignIn::Cancel(session) => LocalRequest::CancelAccountSignIn { session },
            SignIn::Forge { forge, existing } => LocalRequest::StartForgeSignIn { forge, existing },
            SignIn::CancelForge(session) => LocalRequest::CancelForgeSignIn { session },
            SignIn::Disconnect(forge) => LocalRequest::DisconnectForge { forge },
        };
        self.request(&request)
    }

    fn request(&mut self, request: &LocalRequest) -> Result<LocalReply, String> {
        orbist_trace::skip!("Credential requests must never be replayed or logged");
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
                if matches!(
                    request,
                    LocalRequest::Keyed { .. }
                        | LocalRequest::ConfigureMediaProvider { .. }
                        | LocalRequest::WithdrawMediaProvider { .. }
                        | LocalRequest::CheckProcess { .. }
                        | LocalRequest::ConfigureIntegration { .. }
                        | LocalRequest::SetIntegrationPolicy { .. }
                        | LocalRequest::CheckIntegration { .. }
                        | LocalRequest::StoreCredential { .. }
                        | LocalRequest::ConfigureAccount { .. }
                        | LocalRequest::PiKey { .. }
                        | LocalRequest::CustomEndpoint { .. }
                        | LocalRequest::RemoveSecret { .. }
                ) {
                    match self.sync() {
                        Ok(SyncOutcome::Connected) => {}
                        Ok(SyncOutcome::Moved(successor)) => {
                            let wait = self.lost();
                            self.mark_moved(successor.clone(), wait);
                            self.owed = Some(wait);
                            return Err(moved_log(successor.as_deref()));
                        }
                        Err(error) => return Err(error.to_string()),
                    }
                }
                Ok(reply)
            }
            Err(error) => {
                orbist_trace::event!("desktop.request_failed", "error": error.kind().to_string());
                self.mark_lost();
                self.owed = Some(self.lost());
                Err(error.to_string())
            }
        }
    }

    fn flush(&mut self) -> io::Result<FlushOutcome> {
        orbist_trace::skip!("Delivery is traced by the service without the queued message");
        let Some(socket) = self.socket.clone() else {
            return Ok(FlushOutcome::Done { sent: false });
        };
        let mut sent = false;
        loop {
            let Some(next) = queue(&self.outbox).first() else {
                return Ok(FlushOutcome::Done { sent });
            };
            let mut given_up = false;
            let error = match call(&socket, &next.sent()) {
                Ok(LocalReply::Refused { reason }) => {
                    if let RefusalKind::Moved(successor) = classify_refusal(&reason) {
                        return Ok(FlushOutcome::Moved(successor));
                    }
                    Some(reason)
                }
                Ok(LocalReply::Output(output)) if next.request == LocalRequest::InvitePhone => {
                    let mut mirror = held(&self.mirror);
                    mirror.invite = invited(&output);
                    mirror.version += 1;
                    None
                }
                Ok(_) => None,
                Err(error) => {
                    self.tries += 1;
                    if self.tries < TRIES || matches!(next.request, LocalRequest::SteerRun { .. }) {
                        return Err(error);
                    }
                    given_up = !matches!(next.request, LocalRequest::Select { .. });
                    Some(error.to_string())
                }
            };
            sent = true;
            self.tries = 0;
            let refused_words = error.is_some() && next.draft.is_some();
            let result = if given_up || refused_words {
                queue(&self.outbox).mark(&next.key, true)
            } else {
                queue(&self.outbox).remove(&next.key)
            };
            if saved(&self.mirror, result).is_err() {
                return Ok(FlushOutcome::Done { sent });
            }
            if let Some(error) = error {
                orbist_trace::err!("The Orbist service refused a request: {error}");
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
        self.watch_id = self.watch_id.wrapping_add(1);
        self.trace = None;
        self.socket = None;
    }

    fn restart(&mut self) {
        orbist_trace::event!("desktop.service_restarting");
        self.watch_id = self.watch_id.wrapping_add(1);
        self.trace = None;
        self.last_logged_error = None;
        if let Some(socket) = self.socket.take() {
            stop(&socket);
        }
        self.retry = PeerRetryOwner::new();
        let mut mirror = held(&self.mirror);
        mirror.cards.disconnected();
        if mirror.state != State::Moved {
            mirror.transition(State::Restarting);
        }
        mirror.fallback = None;
        mirror.trace_notice = None;
        mirror.remote = false;
        mirror.version += 1;
    }

    fn restart_idle(&mut self) -> Restart {
        let Some(socket) = self.socket.clone() else {
            return Restart::Unowned;
        };
        let watching = u32::try_from(self.watching.load(Ordering::SeqCst)).unwrap_or(u32::MAX);
        let outcome = match call(&socket, &LocalRequest::ShutdownIfIdle { watching }) {
            Ok(LocalReply::Done) => Restart::Done,
            Ok(LocalReply::Refused { reason })
                if reason == orbist_protocol::local::RESTART_DEFERRED =>
            {
                Restart::Busy
            }
            _ => Restart::Unowned,
        };
        orbist_trace::event!("desktop.idle_shutdown", "stopped": outcome == Restart::Done,
            "owned": outcome != Restart::Unowned);
        if outcome != Restart::Done {
            return outcome;
        }
        wait_for_exit(&socket);
        let data = held(&self.mirror).local_data.clone();
        if reachable(&socket, PROBE) || data.is_some_and(|data| !released(&data, EXIT)) {
            orbist_trace::event!("desktop.service_exit_timeout");
            let text =
                tr!("The Orbist service did not finish stopping. Quit Orbist and open it again.");
            orbist_trace::err!("{text}");
            let mut mirror = held(&self.mirror);
            mirror.refused = Some(text.to_owned());
            mirror.version += 1;
            return Restart::Stuck;
        }
        self.socket = None;
        self.restart();
        Restart::Done
    }

    fn check_startup(&mut self) -> bool {
        if self.checked_startup || self.kind != ServiceKind::Existing || self.attempted {
            return false;
        }
        let recovered = {
            let mirror = held(&self.mirror);
            if mirror.fallback.is_some() && mirror.tailscale == TailscaleProbe::Pending {
                return false;
            }
            mirror.fallback.is_some() && matches!(mirror.tailscale, TailscaleProbe::Up(_))
        };
        self.checked_startup = true;
        if recovered {
            orbist_trace::event!("desktop.fallback_recovered");
            self.attempted = true;
            return self.restart_idle() == Restart::Done;
        }
        false
    }

    fn trace_off(&mut self) {
        if self.kind == ServiceKind::Existing && !self.attempted {
            self.attempted = true;
            match self.restart_idle() {
                Restart::Done | Restart::Stuck => return,
                Restart::Busy => self.proved_owned = true,
                Restart::Unowned => {}
            }
        }
        let owned = self.proved_owned || self.kind == ServiceKind::Started;
        let busy = held(&self.mirror).view.as_ref().is_some_and(|view| {
            view.runs.iter().any(|run| {
                !matches!(
                    run.status,
                    orbist_protocol::CrewStatus::Landed | orbist_protocol::CrewStatus::Failed
                )
            })
        });
        let text = if owned && busy {
            tr!(
                "Service tracing is off while work is running. Choose Retry to review what will pause and restart with tracing."
            )
        } else if owned {
            tr!(
                "Service tracing is off. Orbist could not restart automatically. Choose Retry to restart with tracing."
            )
        } else if cfg!(target_os = "macos") {
            tr!(
                "Service tracing is off. On the host, insert --debug before coordinator in ProgramArguments in dev.orbist.service.plist and reload the LaunchAgent."
            )
        } else if cfg!(windows) {
            tr!(
                "Service tracing is off. On the host, add --debug before coordinator in the service's start command, then stop the service and start it again."
            )
        } else {
            tr!(
                "Service tracing is off. On the host, insert --debug before coordinator in orbist.service ExecStart, then run systemctl --user daemon-reload && systemctl --user restart orbist.service."
            )
        };
        orbist_trace::event!("desktop.trace_unavailable", "owned": owned);
        orbist_trace::err!("{text}");
        let mut mirror = held(&self.mirror);
        mirror.trace_notice = Some((text.to_owned(), owned));
        mirror.version += 1;
    }

    fn fail_sync(&mut self, error: &io::Error) -> Duration {
        let wait = self.lost();
        orbist_trace::event!(
            "desktop.sync_failed",
            "error": error.kind().to_string(),
            "retry_ms": wait.as_millis()
        );
        self.log_once(format!("Lost the Orbist service: {error}"));
        self.mark_lost();
        wait
    }

    fn sync_step(&mut self) -> Duration {
        orbist_trace::skip!(
            "Delegates to Worker::sync and transition helpers, which record events"
        );
        match self.sync() {
            Ok(SyncOutcome::Connected) => TICK,
            Ok(SyncOutcome::Moved(successor)) => {
                let wait = self.lost();
                self.mark_moved(successor, wait);
                wait
            }
            Err(error) => self.fail_sync(&error),
        }
    }

    fn step(&mut self) -> Duration {
        if self.socket.is_none() {
            match (self.start)() {
                Ok(found) => {
                    self.kind = found.kind;
                    let remote = found.kind == ServiceKind::Remote;
                    let socket = socket_in(&found.directory);
                    self.socket = Some(socket);
                    let mut mirror = held(&self.mirror);
                    let changed = mirror.fallback != found.fallback
                        || mirror.remote != remote
                        || mirror.refused.is_some();
                    mirror.trace_notice = None;
                    mirror.fallback = found.fallback;
                    mirror.remote = remote;
                    mirror.local_data = (!remote).then_some(found.directory);
                    mirror.refused = None;
                    if changed {
                        mirror.version += 1;
                    }
                }
                Err(error) => {
                    let wait = self.lost();
                    orbist_trace::event!("desktop.connect_failed", "retry_ms": wait.as_millis());
                    let message = format!("{error:#}");
                    self.log_once(format!("Cannot reach the Orbist service: {message}"));
                    let mut mirror = held(&self.mirror);
                    mirror.refused = Some(message);
                    mirror.version += 1;
                    drop(mirror);
                    return wait;
                }
            }
        }
        if self.check_startup() {
            return Duration::ZERO;
        }
        if self.retry.is_connected() {
            match self.flush() {
                Ok(FlushOutcome::Done { .. }) => self.sync_step(),
                Ok(FlushOutcome::Moved(successor)) => {
                    let wait = self.lost();
                    self.mark_moved(successor, wait);
                    wait
                }
                Err(error) => self.fail_sync(&error),
            }
        } else {
            match self.sync() {
                Ok(SyncOutcome::Connected) => match self.flush() {
                    Ok(FlushOutcome::Done { sent: false }) => TICK,
                    Ok(FlushOutcome::Done { sent: true }) => self.sync_step(),
                    Ok(FlushOutcome::Moved(successor)) => {
                        let wait = self.lost();
                        self.mark_moved(successor, wait);
                        wait
                    }
                    Err(error) => self.fail_sync(&error),
                },
                Ok(SyncOutcome::Moved(successor)) => {
                    let wait = self.lost();
                    self.mark_moved(successor, wait);
                    wait
                }
                Err(error) => self.fail_sync(&error),
            }
        }
    }

    fn sync(&mut self) -> io::Result<SyncOutcome> {
        orbist_trace::skip!("Snapshots and transitions already cover view changes");
        let Some(socket) = self.socket.clone() else {
            return Err(io::ErrorKind::NotConnected.into());
        };
        let view = match call(&socket, &LocalRequest::View)? {
            LocalReply::View(view) => view,
            LocalReply::Refused { reason } => {
                if let RefusalKind::Moved(successor) = classify_refusal(&reason) {
                    return Ok(SyncOutcome::Moved(successor));
                }
                return Err(io::Error::other(format!(
                    "the service refused the view: {reason}"
                )));
            }
            _ => return Err(io::Error::other("the service sent no view")),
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
            let reply = call(&socket, &LocalRequest::Records { scope: scope_name })?;
            let LocalReply::Records { records: found } = reply else {
                return Err(io::Error::other("the service sent no records"));
            };
            let found = found
                .into_iter()
                .map(serde_json::from_value)
                .collect::<Result<Vec<Record>, _>>()?;
            records.push((scope, found));
        }
        let permissions = match call(&socket, &LocalRequest::ReadPermissions) {
            Ok(LocalReply::Output(value)) => serde_json::from_value(value).unwrap_or_default(),
            _ => orbist_protocol::local::PermissionView::default(),
        };
        let system1 = match call(&socket, &LocalRequest::ReadSystem1 { scope }) {
            Ok(LocalReply::System1(snapshot)) => Some(snapshot),
            _ => None,
        };
        let first_connect = !self.retry.is_connected();
        if first_connect {
            self.retry.on_connected(self.clock.mono_ms());
            self.watch(socket.clone());
            self.trace = trace::attach(&socket, self.sender.clone(), self.watch_id);
        }
        self.last_logged_error = None;
        let mut mirror = held(&self.mirror);
        if first_connect {
            mirror.cards.reconnect();
        }
        let cards_changed = mirror
            .cards
            .sync_view(&view.cards)
            .is_ok_and(|changes| !changes.is_empty());
        let changed = mirror.state != State::Connected
            || mirror.moved_to.is_some()
            || cards_changed
            || drawn(mirror.view.as_ref()) != drawn(Some(&view))
            || kept(&mirror.records) != kept(&records)
            || mirror.permissions != permissions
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
        mirror.moved_to = None;
        mirror.transition(State::Connected);
        mirror.view = Some(*view);
        mirror.records = records;
        mirror.permissions = permissions;
        mirror.system1 = system1;
        if changed {
            mirror.version += 1;
        }
        Ok(SyncOutcome::Connected)
    }

    fn watch(&mut self, socket: PathBuf) {
        orbist_trace::skip!(
            "watch notifications wake Worker::step, which records desktop.connection_changed and desktop.sync_failed"
        );
        self.watch_id = self.watch_id.wrapping_add(1);
        let id = self.watch_id;
        let sender = self.sender.clone();
        let own = Watching::begin(&self.watching);
        thread::spawn(move || {
            let _own = own;
            let watched = connect(&socket).and_then(|mut stream| {
                send(&mut stream, &LocalRequest::Watch)?;
                loop {
                    match receive(&mut stream)? {
                        LocalReply::View(_) => {
                            if sender.send(Job::Watched(id)).is_err() {
                                return Ok(());
                            }
                        }
                        LocalReply::Refused { .. } => {
                            sender.send(Job::Watched(id)).ok();
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            });
            if watched.is_err() {
                sender.send(Job::Watched(id)).ok();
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
    pub(super) fn new(start: Start, unsent: PathBuf) -> anyhow::Result<Self> {
        orbist_trace::skip!("Worker::run records startup after the thread starts");
        let outbox = Arc::new(Mutex::new(Outbox::load(unsent)?));
        let cards = CardProjection::new()?;
        let mirror = Arc::new(Mutex::new(Mirror {
            local_data: None,
            view: None,
            cards,
            records: Vec::new(),
            wanted: vec![Scope::Engine],
            system1_scope: None,
            permissions: orbist_protocol::local::PermissionView::default(),
            system1: None,
            state: State::default(),
            moved_to: None,
            fallback: None,
            remote: false,
            trace_notice: None,
            refused: None,
            failures: Vec::new(),
            version: 0,
            starting: None,
            invite: None,
            minutes: None,
            tailscale: TailscaleProbe::default(),
        }));
        let (jobs, received) = channel();
        let (stop_tailscale, tailscale_stop) = channel();
        let worker = Worker::new(
            Arc::clone(&mirror),
            received,
            jobs.clone(),
            start,
            Arc::clone(&outbox),
        );
        thread::spawn(move || worker.run());
        spawn_tailscale_probe(Arc::clone(&mirror), tailscale_stop);
        Ok(Self {
            mirror,
            outbox,
            jobs,
            stop_tailscale,
        })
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

    pub(super) fn send_sign_in_without_replay(&self, request: SignIn) -> Result<(), String> {
        orbist_trace::event!("desktop.sign_in_requested");
        let mut mirror = self.mirror();
        if mirror.remote
            && !matches!(
                &request,
                SignIn::Start { device: true, .. } | SignIn::Cancel(_)
            )
        {
            return Err(tr!("Only device sign-in is available over this connection.").to_owned());
        }
        if mirror.state != State::Connected {
            return Err(tr!("The Orbist service is not connected").to_owned());
        }
        let starting = match &request {
            SignIn::Start { provider, .. } => Some(provider.clone()),
            _ => None,
        };
        self.jobs
            .send(Job::SignIn(request))
            .map_err(|error| error.to_string())?;
        if starting.is_some() {
            mirror.starting = starting;
        }
        Ok(())
    }

    pub(super) fn device_request(
        &self,
        request: LocalRequest,
    ) -> Option<crate::sources::DeviceReply> {
        orbist_trace::skip!("Queue one settings request without replay or credential logging");
        let (done, reply) = channel();
        self.jobs.send(Job::Request(request, done)).ok()?;
        Some(reply)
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

    pub(super) fn steering(&self, task: &str) -> bool {
        orbist_trace::skip!("Read-only outbox query during record rendering");
        queue(&self.outbox).steering(task)
    }

    pub(super) fn send(
        &self,
        request: LocalRequest,
        draft: Option<(String, String)>,
    ) -> Result<(), String> {
        orbist_trace::skip!("Desktop actions trace their enqueue result without message contents");
        if !matches!(request, LocalRequest::SteerRun { .. })
            && self.mirror().state != State::Connected
        {
            return Err(tr!("The Orbist service is not connected").to_owned());
        }
        let result = queue(&self.outbox).push(request, draft);
        saved(&self.mirror, result)?;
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
        orbist_trace::skip!("Live workspace traces the resend");
        let result = queue(&self.outbox).mark(key, false);
        if saved(&self.mirror, result).is_ok() {
            self.jobs.send(Job::Changed).ok();
        }
    }

    pub(super) fn discard(&self, key: &str) {
        orbist_trace::skip!("Live workspace traces the discard");
        let result = queue(&self.outbox).remove(key);
        saved(&self.mirror, result).ok();
    }

    pub(super) fn rejoin(&self, own: PathBuf) {
        orbist_trace::event!("desktop.link_rejoin");
        {
            let mut mirror = held(&self.mirror);
            mirror.cards.disconnected();
            mirror.transition(State::Restarting);
            mirror.moved_to = None;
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use orbist_remote::paths::{REOPEN_BURST, retry_delay};

    use super::*;

    fn worker(start: Start, directory: &Path) -> anyhow::Result<Worker> {
        let mirror = Arc::new(Mutex::new(Mirror {
            local_data: None,
            view: None,
            cards: CardProjection::new()?,
            records: Vec::new(),
            wanted: vec![Scope::Engine],
            system1_scope: None,
            permissions: orbist_protocol::local::PermissionView::default(),
            system1: None,
            state: State::default(),
            moved_to: None,
            fallback: None,
            remote: false,
            trace_notice: None,
            refused: None,
            failures: Vec::new(),
            version: 0,
            starting: None,
            invite: None,
            minutes: None,
            tailscale: TailscaleProbe::default(),
        }));
        let (sender, jobs) = channel();
        let outbox = Arc::new(Mutex::new(Outbox::load(directory.join("unsent.json"))?));
        Ok(Worker::new(mirror, jobs, sender, start, outbox))
    }

    fn missing(directory: &Path) -> Start {
        let directory = directory.to_path_buf();
        Box::new(move || {
            Ok(Found {
                directory: directory.clone(),
                fallback: None,
                kind: ServiceKind::External,
            })
        })
    }

    fn skewed(worker: &mut Worker) -> Arc<AtomicU64> {
        let skew = Arc::new(AtomicU64::new(0));
        let ahead = Arc::clone(&skew);
        worker.clock = Clock::new(Box::new(move || system_ms() + ahead.load(Ordering::SeqCst)));
        skew
    }

    fn capped(step: u32, random: f64) -> Duration {
        retry_delay(f64::from(step), random, false).min(LONGEST_WAIT)
    }

    #[test]
    fn a_service_that_cannot_start_backs_off_on_the_shared_ladder() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let start: Start = Box::new(|| anyhow::bail!("no service"));
        let mut worker = worker(start, directory.path())?;
        worker.jitter = || 1.0;
        for step in 0..12 {
            assert_eq!(worker.step(), capped(step, 1.0), "failure {step}");
        }
        assert_eq!(worker.retry.failures(), 12);
        worker.jitter = || 0.0;
        assert_eq!(worker.step(), capped(12, 0.0));
        Ok(())
    }

    #[test]
    fn backoff_has_jitter_within_the_shared_bounds() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let start: Start = Box::new(|| anyhow::bail!("no service"));
        let mut worker = worker(start, directory.path())?;
        for step in 0..8 {
            let wait = worker.step();
            assert!(
                (capped(step, 0.0)..=capped(step, 1.0)).contains(&wait),
                "failure {step}: {wait:?}"
            );
            assert!(wait >= Duration::from_secs(1), "never the old 500 ms retry");
        }
        Ok(())
    }

    #[test]
    fn a_service_that_starts_and_drops_does_not_reset_the_ladder() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let mut worker = worker(missing(directory.path()), directory.path())?;
        worker.jitter = || 1.0;
        for step in 0..10 {
            assert_eq!(worker.step(), capped(step, 1.0), "flap {step}");
            assert!(worker.socket.is_none());
            assert_eq!(held(&worker.mirror).state, State::Lost);
        }
        Ok(())
    }

    #[test]
    fn a_wake_while_backing_off_skips_the_wait() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let start: Start = Box::new(|| anyhow::bail!("no service"));
        let mut worker = worker(start, directory.path())?;
        let skew = skewed(&mut worker);
        for _ in 0..5 {
            worker.step();
        }
        assert_eq!(worker.retry.failures(), 5);
        assert_eq!(worker.on_tick(), None, "no wake, no change");
        assert_eq!(worker.retry.failures(), 5);

        skew.store(120_000, Ordering::SeqCst);
        assert_eq!(worker.on_tick(), Some(Duration::ZERO));
        assert_eq!(worker.retry.failures(), 0, "the ladder starts over");

        skew.store(120_000 - 30_000, Ordering::SeqCst);
        assert_eq!(
            worker.on_tick(),
            Some(Duration::ZERO),
            "a clock stepped back is a wake too"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_wake_keeps_a_service_that_has_not_answered_yet() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let socket = directory.path().join(SOCKET);
        let _listener = std::os::unix::net::UnixListener::bind(&socket)?;
        let mut worker = worker(missing(directory.path()), directory.path())?;
        let skew = skewed(&mut worker);
        worker.socket = Some(socket);
        worker.retry.on_connected(worker.clock.mono_ms());
        skew.store(120_000, Ordering::SeqCst);
        assert_eq!(worker.on_tick(), None, "silence is inconclusive: keep it");
        assert!(worker.socket.is_some());
        Ok(())
    }

    #[test]
    fn a_wake_replaces_a_service_that_is_gone_after_the_reopen_wait() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let mut worker = worker(missing(directory.path()), directory.path())?;
        let skew = skewed(&mut worker);
        worker.socket = Some(directory.path().join(SOCKET));
        worker.retry.on_connected(worker.clock.mono_ms());
        skew.store(120_000, Ordering::SeqCst);
        let wait = worker.on_tick().expect("a dead service is replaced");
        assert!(!wait.is_zero(), "the reopen budget still applies");
        assert!(worker.socket.is_none());
        assert_eq!(held(&worker.mirror).state, State::Lost);
        Ok(())
    }

    #[test]
    fn a_flapping_service_stays_capped_on_wake_and_never_exceeds_thirty_seconds()
    -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let mut worker = worker(missing(directory.path()), directory.path())?;
        let skew = skewed(&mut worker);
        worker.jitter = || 1.0;

        for step in 0..REOPEN_BURST {
            let wait = worker.step();
            assert!(
                wait <= LONGEST_WAIT,
                "flap {step} wait {wait:?} exceeded {LONGEST_WAIT:?}"
            );
            assert!(worker.socket.is_none());
            assert_eq!(held(&worker.mirror).state, State::Lost);
        }

        let capped_wait = worker.step();
        assert_eq!(capped_wait, LONGEST_WAIT);
        let failures = worker.retry.failures();
        assert_eq!(failures, u32::try_from(REOPEN_BURST)? + 1);

        skew.store(120_000, Ordering::SeqCst);
        assert_eq!(
            worker.on_tick(),
            None,
            "wake during capped burst must not skip the wait"
        );
        assert_eq!(worker.retry.failures(), failures);

        skew.store(120_000 - 30_000, Ordering::SeqCst);
        assert_eq!(
            worker.on_tick(),
            None,
            "clock jump during capped burst must not skip the wait"
        );
        assert_eq!(worker.retry.failures(), failures);

        worker.jitter = || 0.0;
        let next_wait = worker.step();
        assert!(next_wait <= LONGEST_WAIT);
        assert_eq!(next_wait, LONGEST_WAIT);
        Ok(())
    }

    #[test]
    fn moved_successor_parses_not_leader_and_stale_generation() {
        assert_eq!(
            classify_refusal("not leader, current coordinator is studio"),
            RefusalKind::Moved(Some("studio".to_owned()))
        );
        assert_eq!(
            classify_refusal(&Refusal::StaleGeneration.to_string()),
            RefusalKind::Moved(None)
        );
        assert_eq!(classify_refusal("some other error"), RefusalKind::Other);
    }

    #[cfg(unix)]
    fn sample_view() -> LocalView {
        LocalView {
            pinned_notes: Vec::new(),
            fleet: orbist_protocol::fleet::View {
                authority: Some(1),
                ..orbist_protocol::fleet::View::default()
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
            machines: Vec::new(),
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
        }
    }

    #[cfg(unix)]
    fn serve_one(
        stream: &mut std::os::unix::net::UnixStream,
        reply: &LocalReply,
    ) -> io::Result<LocalRequest> {
        let mut length = [0; 4];
        stream.read_exact(&mut length)?;
        let size = usize::try_from(u32::from_be_bytes(length)).map_err(io::Error::other)?;
        let mut body = vec![0; size];
        stream.read_exact(&mut body)?;
        let request: LocalRequest = serde_json::from_slice(&body)?;
        let encoded = serde_json::to_vec(reply)?;
        let out_len = u32::try_from(encoded.len()).map_err(io::Error::other)?;
        stream.write_all(&out_len.to_be_bytes())?;
        stream.write_all(&encoded)?;
        Ok(request)
    }

    #[cfg(unix)]
    #[test]
    fn only_a_service_that_proves_ownership_is_called_owned() -> anyhow::Result<()> {
        use std::os::unix::net::UnixListener;
        let _listener = orbist_trace::subscribe();
        for (reason, owned) in [
            (orbist_protocol::local::NOT_DESKTOP_STARTED, false),
            (orbist_protocol::local::RESTART_DEFERRED, true),
        ] {
            let directory = tempfile::tempdir()?;
            let mut worker = worker(missing(directory.path()), directory.path())?;
            worker.kind = ServiceKind::Existing;
            let socket = socket_in(directory.path());
            worker.socket = Some(socket.clone());
            let listener = UnixListener::bind(&socket)?;
            let server = thread::spawn(move || -> io::Result<_> {
                let (mut stream, _) = listener.accept()?;
                let reply = LocalReply::Refused {
                    reason: reason.to_owned(),
                };
                serve_one(&mut stream, &reply)
            });
            worker.trace_off();
            let request = server
                .join()
                .map_err(|_| anyhow::anyhow!("server panicked"))?;
            assert_eq!(request?, LocalRequest::ShutdownIfIdle { watching: 0 });
            assert_eq!(worker.proved_owned, owned);
            assert!(worker.socket.is_some());
            let notice = held(&worker.mirror).trace_notice.clone().expect("a notice");
            assert_eq!(notice.1, owned);
            assert_eq!(notice.0.contains("On the host"), !owned);
        }
        Ok(())
    }

    #[test]
    fn a_service_still_holding_its_lock_has_not_exited() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let patience = Duration::from_millis(100);
        assert!(released(directory.path(), patience));
        let lock = fs::File::create(directory.path().join(orbist_headless::SERVICE_LOCK))?;
        lock.try_lock()?;
        assert!(!released(directory.path(), patience));
        drop(lock);
        assert!(released(directory.path(), patience));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn fallback_retries_only_once_after_a_successful_status() -> anyhow::Result<()> {
        use std::os::unix::net::UnixListener;
        let _listener = orbist_trace::subscribe();
        for recovered in [false, true] {
            let directory = tempfile::tempdir()?;
            let mut worker = worker(missing(directory.path()), directory.path())?;
            worker.kind = ServiceKind::Existing;
            let socket = socket_in(directory.path());
            worker.socket = Some(socket.clone());
            held(&worker.mirror).fallback = Some("offline".to_owned());
            assert!(!worker.check_startup());
            held(&worker.mirror).tailscale = if recovered {
                TailscaleProbe::Up("100.64.0.1".to_owned())
            } else {
                TailscaleProbe::Unreadable
            };
            let listener = UnixListener::bind(&socket)?;
            let server = thread::spawn(move || -> io::Result<_> {
                let (mut stream, _) = listener.accept()?;
                drop(listener);
                serve_one(&mut stream, &LocalReply::Done)
            });
            assert_eq!(worker.check_startup(), recovered);
            if !recovered {
                drop(std::os::unix::net::UnixStream::connect(&socket)?);
            }
            let request = server
                .join()
                .map_err(|_| anyhow::anyhow!("server panicked"))?;
            if recovered {
                assert_eq!(request?, LocalRequest::ShutdownIfIdle { watching: 0 });
                assert!(worker.socket.is_none());
                assert_eq!(held(&worker.mirror).state, State::Restarting);
            } else {
                assert!(request.is_err());
                assert!(worker.socket.is_some());
            }
            worker.socket = Some(socket);
            held(&worker.mirror).fallback = Some("offline".to_owned());
            assert!(!worker.check_startup());
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_moved_home_refusal_backs_off_without_log_spam_and_reconnects() -> anyhow::Result<()> {
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let directory = tempfile::tempdir()?;
        let socket = directory.path().join(SOCKET);
        let listener = UnixListener::bind(&socket)?;
        let active = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let views = Arc::new(AtomicUsize::new(0));
        let active_server = Arc::clone(&active);
        let stop_server = Arc::clone(&stop);
        let views_server = Arc::clone(&views);
        listener.set_nonblocking(true)?;
        let server = thread::spawn(move || {
            while !stop_server.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut len = [0; 4];
                        if stream.read_exact(&mut len).is_err() {
                            continue;
                        }
                        let Ok(size) = usize::try_from(u32::from_be_bytes(len)) else {
                            continue;
                        };
                        let mut body = vec![0; size];
                        if stream.read_exact(&mut body).is_err() {
                            continue;
                        }
                        let Ok(request) = serde_json::from_slice::<LocalRequest>(&body) else {
                            continue;
                        };
                        let reply = match request {
                            LocalRequest::View => {
                                views_server.fetch_add(1, Ordering::SeqCst);
                                if active_server.load(Ordering::SeqCst) {
                                    LocalReply::View(Box::new(sample_view()))
                                } else {
                                    LocalReply::Refused {
                                        reason: "not leader, current coordinator is standby"
                                            .to_owned(),
                                    }
                                }
                            }
                            LocalRequest::Records { .. } => LocalReply::Records {
                                records: Vec::new(),
                            },
                            _ => LocalReply::Done,
                        };
                        if let Ok(encoded) = serde_json::to_vec(&reply)
                            && let Ok(out_len) = u32::try_from(encoded.len())
                        {
                            stream.write_all(&out_len.to_be_bytes()).ok();
                            stream.write_all(&encoded).ok();
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let mut worker = worker(missing(directory.path()), directory.path())?;
        worker.jitter = || 1.0;
        for step in 0..8 {
            assert_eq!(worker.step(), capped(step, 1.0), "moved {step}");
            assert!(worker.socket.is_none());
            assert_eq!(held(&worker.mirror).state, State::Moved);
            assert_eq!(held(&worker.mirror).moved_to.as_deref(), Some("standby"));
        }
        assert_eq!(worker.logs, 1, "repeated move refusals must log only once");
        assert_eq!(views.load(Ordering::SeqCst), 8);

        active.store(true, Ordering::SeqCst);
        worker.restart();
        assert_eq!(held(&worker.mirror).state, State::Moved);
        assert_eq!(held(&worker.mirror).moved_to.as_deref(), Some("standby"));
        assert_eq!(worker.step(), TICK);
        assert_eq!(held(&worker.mirror).state, State::Connected);
        assert_eq!(held(&worker.mirror).moved_to, None);
        assert!(worker.last_logged_error.is_none());

        stop.store(true, Ordering::SeqCst);
        server.join().ok();
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_watch_close_never_bypasses_backoff_while_disconnected() -> anyhow::Result<()> {
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let directory = tempfile::tempdir()?;
        let socket = directory.path().join(SOCKET);
        let listener = UnixListener::bind(&socket)?;
        let stop = Arc::new(AtomicBool::new(false));
        let views = Arc::new(AtomicUsize::new(0));
        let stop_server = Arc::clone(&stop);
        let views_server = Arc::clone(&views);
        listener.set_nonblocking(true)?;
        let server = thread::spawn(move || {
            while !stop_server.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let reply = LocalReply::Refused {
                            reason: "not leader, current coordinator is standby".to_owned(),
                        };
                        if let Ok(LocalRequest::View) = serve_one(&mut stream, &reply) {
                            views_server.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let link = Link::new(
            missing(directory.path()),
            directory.path().join("unsent.json"),
        )?;
        link.settle();
        let before = views.load(Ordering::SeqCst);
        for watch_id in 0..20 {
            link.jobs.send(Job::Watched(watch_id)).ok();
            link.jobs.send(Job::Changed).ok();
        }
        thread::sleep(Duration::from_millis(200));
        let after = views.load(Ordering::SeqCst);
        assert_eq!(
            after, before,
            "backoff must prevent View polling on watch close while disconnected"
        );
        assert_eq!(link.mirror().state, State::Moved);
        assert_eq!(link.mirror().moved_to.as_deref(), Some("standby"));

        stop.store(true, Ordering::SeqCst);
        drop(link);
        server.join().ok();
        Ok(())
    }
}

#[cfg(all(test, windows))]
#[path = "link/tests.rs"]
mod windows_tests;
