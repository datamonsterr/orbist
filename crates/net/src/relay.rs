use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::JoinHandle,
    time::timeout,
};

use crate::{NetError, Route, Stream};

const MAX_CONTROL_BYTES: usize = 4096;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
const PAIR_WAIT: Duration = Duration::from_secs(2);

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayEndpoint {
    pub address: SocketAddr,
    pub token: String,
    #[serde(default = "default_true")]
    pub primary: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Serialize, Deserialize)]
enum RelayHello {
    Serve { token: String, host_pin: String },
    Dial { token: String, target_pin: String },
}

#[derive(Debug, Serialize, Deserialize)]
enum RelayAck {
    Ready,
    Refused { reason: String },
}

async fn write_control<T: Serialize + Sync>(stream: &mut TcpStream, msg: &T) -> Result<(), NetError> {
    let bytes = serde_json::to_vec(msg).map_err(|error| NetError::Relay(error.to_string()))?;
    let len = u32::try_from(bytes.len())
        .ok()
        .filter(|_| bytes.len() <= MAX_CONTROL_BYTES)
        .ok_or_else(|| NetError::Relay("relay control message too large".to_owned()))?;
    stream.write_u32(len).await?;
    stream.write_all(&bytes).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_control<T: DeserializeOwned>(stream: &mut TcpStream) -> Result<T, NetError> {
    let len = stream.read_u32().await.map_err(closed)?;
    let len = usize::try_from(len).unwrap_or(usize::MAX);
    if len > MAX_CONTROL_BYTES {
        return Err(NetError::Relay("relay control message too large".to_owned()));
    }
    let mut buf = vec![0; len];
    stream.read_exact(&mut buf).await.map_err(closed)?;
    serde_json::from_slice(&buf).map_err(|error| NetError::Relay(error.to_string()))
}

fn closed(error: io::Error) -> NetError {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        NetError::Closed
    } else {
        NetError::Io(error)
    }
}

#[derive(Debug, Clone)]
pub struct RelayRoute {
    endpoint: RelayEndpoint,
    target_pin: String,
}

impl RelayRoute {
    #[must_use]
    pub fn new(endpoint: RelayEndpoint, target_pin: String) -> Self {
        Self {
            endpoint,
            target_pin,
        }
    }

    #[must_use]
    pub fn endpoint(&self) -> &RelayEndpoint {
        &self.endpoint
    }

    pub async fn open_stream(&self) -> Result<Stream, NetError> {
        if !self.endpoint.enabled {
            return Err(NetError::RelayDisabled);
        }
        let mut stream = TcpStream::connect(self.endpoint.address)
            .await
            .map_err(|_| NetError::Unreachable(self.endpoint.address))?;
        let hello = RelayHello::Dial {
            token: self.endpoint.token.clone(),
            target_pin: self.target_pin.clone(),
        };
        timeout(CONTROL_TIMEOUT, write_control(&mut stream, &hello))
            .await
            .map_err(|_| NetError::TimedOut)??;
        let ack: RelayAck = timeout(CONTROL_TIMEOUT, read_control(&mut stream))
            .await
            .map_err(|_| NetError::TimedOut)??;
        match ack {
            RelayAck::Ready => Ok(Box::new(stream)),
            RelayAck::Refused { reason } => Err(NetError::Relay(reason)),
        }
    }
}

impl Route for RelayRoute {
    async fn open(&self, _address: SocketAddr) -> Result<Stream, NetError> {
        self.open_stream().await
    }
}

#[derive(Debug, Clone)]
pub struct RelayListener {
    endpoint: RelayEndpoint,
    host_pin: String,
}

impl RelayListener {
    #[must_use]
    pub fn new(endpoint: RelayEndpoint, host_pin: String) -> Self {
        Self { endpoint, host_pin }
    }

    #[must_use]
    pub fn endpoint(&self) -> &RelayEndpoint {
        &self.endpoint
    }

    pub async fn accept_stream(&self) -> Result<(Stream, SocketAddr), NetError> {
        if !self.endpoint.enabled {
            return Err(NetError::RelayDisabled);
        }
        let mut stream = TcpStream::connect(self.endpoint.address)
            .await
            .map_err(|_| NetError::Unreachable(self.endpoint.address))?;
        let hello = RelayHello::Serve {
            token: self.endpoint.token.clone(),
            host_pin: self.host_pin.clone(),
        };
        timeout(CONTROL_TIMEOUT, write_control(&mut stream, &hello))
            .await
            .map_err(|_| NetError::TimedOut)??;
        let ack: RelayAck = read_control(&mut stream).await?;
        match ack {
            RelayAck::Ready => Ok((Box::new(stream), self.endpoint.address)),
            RelayAck::Refused { reason } => Err(NetError::Relay(reason)),
        }
    }
}

#[derive(Clone, Default)]
pub struct RelayTap {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl RelayTap {
    fn record(&self, chunk: &[u8]) {
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(chunk);
    }

    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    pub fn contains_slice(&self, needle: &[u8]) -> bool {
        if needle.is_empty() {
            return true;
        }
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .windows(needle.len())
            .any(|window| window == needle)
    }
}

struct RelayState {
    tokens: BTreeSet<String>,
    hosts: BTreeMap<String, VecDeque<TcpStream>>,
    waiters: BTreeMap<String, VecDeque<oneshot::Sender<TcpStream>>>,
    active: Vec<JoinHandle<()>>,
}

impl RelayState {
    fn new(tokens: impl IntoIterator<Item = String>) -> Self {
        Self {
            tokens: tokens.into_iter().collect(),
            hosts: BTreeMap::new(),
            waiters: BTreeMap::new(),
            active: Vec::new(),
        }
    }

    fn prune_active(&mut self) {
        self.active.retain(|handle| !handle.is_finished());
    }
}

pub struct RelayServer {
    address: SocketAddr,
    state: Arc<Mutex<RelayState>>,
    tap: RelayTap,
    accept_task: JoinHandle<()>,
}

impl RelayServer {
    pub async fn bind(
        address: SocketAddr,
        tokens: impl IntoIterator<Item = String>,
    ) -> Result<Self, NetError> {
        let listener = TcpListener::bind(address).await?;
        let local_address = listener.local_addr()?;
        let state = Arc::new(Mutex::new(RelayState::new(tokens)));
        let tap = RelayTap::default();
        let loop_state = Arc::clone(&state);
        let loop_tap = tap.clone();
        let accept_task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = Arc::clone(&loop_state);
                let tap = loop_tap.clone();
                tokio::spawn(async move {
                    handle_relay_peer(stream, state, tap).await;
                });
            }
        });
        Ok(Self {
            address: local_address,
            state,
            tap,
            accept_task,
        })
    }

    #[must_use]
    pub fn local_address(&self) -> SocketAddr {
        self.address
    }

    #[must_use]
    pub fn tap(&self) -> RelayTap {
        self.tap.clone()
    }

    pub fn authorize(&self, token: String) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .tokens
            .insert(token);
    }

    pub fn revoke(&self, token: &str) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .tokens
            .remove(token);
    }

    pub fn drop_active(&self) {
        let handles = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut guard.active)
        };
        for handle in handles {
            handle.abort();
        }
    }
}

impl Drop for RelayServer {
    fn drop(&mut self) {
        self.accept_task.abort();
        self.drop_active();
    }
}

async fn handle_relay_peer(
    mut stream: TcpStream,
    state: Arc<Mutex<RelayState>>,
    tap: RelayTap,
) {
    let Ok(Ok(hello)) = timeout(CONTROL_TIMEOUT, read_control::<RelayHello>(&mut stream)).await
    else {
        return;
    };
    match hello {
        RelayHello::Serve { token, host_pin } => {
            let authorized = state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .tokens
                .contains(&token);
            if !authorized {
                let _ = write_control(
                    &mut stream,
                    &RelayAck::Refused {
                        reason: "unauthorized relay token".to_owned(),
                    },
                )
                .await;
                return;
            }
            let waiting_client = {
                let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
                let mut matched = None;
                if let Some(queue) = guard.waiters.get_mut(&host_pin) {
                    while let Some(tx) = queue.pop_front() {
                        if !tx.is_closed() {
                            matched = Some(tx);
                            break;
                        }
                    }
                    if queue.is_empty() {
                        guard.waiters.remove(&host_pin);
                    }
                }
                if matched.is_none() {
                    guard.hosts.entry(host_pin).or_default().push_back(stream);
                    return;
                }
                matched
            };
            if let Some(tx) = waiting_client {
                let _ = tx.send(stream);
            }
        }
        RelayHello::Dial { token, target_pin } => {
            let authorized = state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .tokens
                .contains(&token);
            if !authorized {
                let _ = write_control(
                    &mut stream,
                    &RelayAck::Refused {
                        reason: "unauthorized relay token".to_owned(),
                    },
                )
                .await;
                return;
            }
            let host = match take_or_wait_host(&state, &target_pin).await {
                Some(host) => host,
                None => {
                    let _ = write_control(
                        &mut stream,
                        &RelayAck::Refused {
                            reason: "target host is not connected to relay".to_owned(),
                        },
                    )
                    .await;
                    return;
                }
            };
            spawn_splice(host, stream, &state, tap);
        }
    }
}

async fn take_or_wait_host(state: &Arc<Mutex<RelayState>>, target_pin: &str) -> Option<TcpStream> {
    let rx = {
        let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(queue) = guard.hosts.get_mut(target_pin) {
            if let Some(host) = queue.pop_front() {
                if queue.is_empty() {
                    guard.hosts.remove(target_pin);
                }
                return Some(host);
            }
        }
        let (tx, rx) = oneshot::channel();
        guard
            .waiters
            .entry(target_pin.to_owned())
            .or_default()
            .push_back(tx);
        rx
    };
    timeout(PAIR_WAIT, rx).await.ok().and_then(Result::ok)
}

fn spawn_splice(
    mut host: TcpStream,
    mut client: TcpStream,
    state: &Arc<Mutex<RelayState>>,
    tap: RelayTap,
) {
    let handle = tokio::spawn(async move {
        if write_control(&mut host, &RelayAck::Ready).await.is_err() {
            return;
        }
        if write_control(&mut client, &RelayAck::Ready).await.is_err() {
            return;
        }
        let (mut host_r, mut host_w) = host.into_split();
        let (mut client_r, mut client_w) = client.into_split();
        let tap_a = tap.clone();
        let a_to_b = async move {
            let mut buf = [0u8; 8192];
            loop {
                let Ok(n) = host_r.read(&mut buf).await else {
                    break;
                };
                if n == 0 {
                    break;
                }
                tap_a.record(&buf[..n]);
                if client_w.write_all(&buf[..n]).await.is_err() {
                    break;
                }
            }
            let _ = client_w.shutdown().await;
        };
        let b_to_a = async move {
            let mut buf = [0u8; 8192];
            loop {
                let Ok(n) = client_r.read(&mut buf).await else {
                    break;
                };
                if n == 0 {
                    break;
                }
                tap.record(&buf[..n]);
                if host_w.write_all(&buf[..n]).await.is_err() {
                    break;
                }
            }
            let _ = host_w.shutdown().await;
        };
        tokio::join!(a_to_b, b_to_a);
    });
    let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
    guard.prune_active();
    guard.active.push(handle);
}
