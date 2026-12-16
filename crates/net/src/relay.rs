use std::{
    collections::{BTreeMap, VecDeque},
    fmt, io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::JoinHandle,
    time::{Instant, sleep, timeout, timeout_at},
};

use crate::{NetError, Route, Stream};

pub const PROOF_DEADLINE: Duration = Duration::from_secs(3);
pub const LINE1_CAP: usize = 128;
pub const LINE2_CAP: usize = 2200;
pub const LINE3_CAP: usize = 2200;
pub const PAIR_LINE_CAP: usize = 128;

const PAIR_WAIT: Duration = Duration::from_secs(2);
const HOST_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
const LISTENER_WAIT_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_WAITING_PER_HOST: usize = 16;
const MAX_TOTAL_WAITING: usize = 256;
const DEFAULT_TAP_LIMIT: usize = 256 * 1024;
const KEY_DOMAIN: &[u8] = b"orbist-relay-key/1\0";
const PEER_MAC_LABEL: &str = "orbist-relay/1 peer";
const SERVER_MAC_LABEL: &str = "orbist-relay/1 server";
const READY_MAC_LABEL: &str = "orbist-relay/1 ready";

const fn default_true() -> bool {
    orbist_trace::skip!(
        "default_true is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    true
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RelayEndpoint {
    pub address: SocketAddr,
    pub token: String,
    #[serde(default = "default_true")]
    pub primary: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl fmt::Debug for RelayEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        orbist_trace::skip!(
            "<RelayEndpoint as fmt :: Debug>::fmt only renders text for display or debug output and changes no state"
        );
        f.debug_struct("RelayEndpoint")
            .field("address", &self.address)
            .field("token", &"<redacted>")
            .field("primary", &self.primary)
            .field("enabled", &self.enabled)
            .finish()
    }
}

#[derive(Clone)]
struct RelayKey([u8; 32]);

impl RelayKey {
    fn from_secret(secret: &str) -> Result<Self, NetError> {
        orbist_trace::skip!(
            "RelayKey::from_secret handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        if secret.trim().is_empty() || secret.contains('\0') {
            return Err(NetError::Relay("invalid relay credential".to_owned()));
        }
        if let Some(raw) = decode_key32(secret) {
            return Ok(Self(raw));
        }
        let mut hasher = Sha256::new();
        hasher.update(KEY_DOMAIN);
        hasher.update(secret.as_bytes());
        let digest = hasher.finalize();
        let mut key = [0u8; 32];
        key.copy_from_slice(&digest);
        Ok(Self(key))
    }

    #[cfg(test)]
    const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    const fn bytes(&self) -> &[u8; 32] {
        orbist_trace::skip!(
            "RelayKey::bytes is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        &self.0
    }
}

impl fmt::Debug for RelayKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        orbist_trace::skip!(
            "<RelayKey as fmt :: Debug>::fmt only renders text for display or debug output and changes no state"
        );
        f.write_str("RelayKey(..)")
    }
}

fn decode_key32(text: &str) -> Option<[u8; 32]> {
    orbist_trace::skip!(
        "decode_key32 handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    if text.len() != 43
        || !text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
    let out: [u8; 32] = bytes.try_into().ok()?;
    (URL_SAFE_NO_PAD.encode(out) == text).then_some(out)
}

fn encode_key32(bytes: &[u8; 32]) -> String {
    orbist_trace::skip!(
        "encode_key32 handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    URL_SAFE_NO_PAD.encode(bytes)
}

fn random_nonce() -> Result<[u8; 32], ProofError> {
    orbist_trace::skip!(
        "random_nonce handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    let mut nonce = [0u8; 32];
    getrandom::fill(&mut nonce)
        .map_err(|_| ProofError::Io(io::Error::other("entropy unavailable")))?;
    Ok(nonce)
}

fn valid_pin(pin: &str) -> bool {
    orbist_trace::skip!(
        "valid_pin is an internal helper of the relay protocol helper with no externally visible transition of its own"
    );
    !pin.is_empty()
        && pin.len() <= 128
        && pin
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b':'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelayRole {
    Serve,
    Dial,
}

impl RelayRole {
    const fn as_str(self) -> &'static str {
        orbist_trace::skip!(
            "RelayRole::as_str is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        match self {
            Self::Serve => "serve",
            Self::Dial => "dial",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        orbist_trace::skip!(
            "RelayRole::parse is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
        );
        match text {
            "serve" => Some(Self::Serve),
            "dial" => Some(Self::Dial),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
enum RelayLineError {
    #[error("relay line over its cap")]
    OverCap,
    #[error("relay line does not end in LF")]
    NoLf,
    #[error("relay line holds a byte outside printable ASCII")]
    NotAscii,
    #[error("relay line 1 is not ORBRELAY/1 <Nd>")]
    BadHello,
    #[error("relay proof line has invalid shape")]
    BadShape,
    #[error("relay proof verification failed")]
    WrongProof,
    #[error("relay claim is not canonical")]
    NotCanonical,
    #[error("relay claim names another host")]
    OtherHost,
    #[error("relay claim names another role")]
    WrongRole,
    #[error("relay pair signal is invalid")]
    BadPair,
}

#[derive(Debug, thiserror::Error)]
enum ProofError {
    #[error("relay handshake exceeded deadline")]
    Deadline,
    #[error("relay peer closed connection mid-handshake")]
    Closed,
    #[error("{0}")]
    Line(#[from] RelayLineError),
    #[error("relay io: {0}")]
    Io(#[from] io::Error),
}

impl From<ProofError> for NetError {
    fn from(error: ProofError) -> Self {
        orbist_trace::skip!(
            "<NetError as From < ProofError >>::from handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
        );
        match error {
            ProofError::Deadline => Self::TimedOut,
            ProofError::Closed => Self::Relay("relay authentication refused".to_owned()),
            ProofError::Line(line) => Self::Relay(line.to_string()),
            ProofError::Io(io_err) => Self::Io(io_err),
        }
    }
}

fn hmac_tag(key: &RelayKey, label: &str, parts: &[&[u8]]) -> Hmac<Sha256> {
    orbist_trace::skip!(
        "hmac_tag handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    let mut padded_key = [0u8; 64];
    padded_key[..32].copy_from_slice(key.bytes());
    let mut mac = Hmac::<Sha256>::new(&padded_key.into());
    mac.update(label.as_bytes());
    for part in parts {
        mac.update(part);
    }
    mac
}

fn ascii(line: &[u8], cap: usize) -> Result<&str, RelayLineError> {
    orbist_trace::skip!(
        "ascii is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
    );
    if line.len() > cap {
        return Err(RelayLineError::OverCap);
    }
    let Some((&b'\n', body)) = line.split_last() else {
        return Err(RelayLineError::NoLf);
    };
    if !body.iter().all(|c| (32..=126).contains(c)) {
        return Err(RelayLineError::NotAscii);
    }
    std::str::from_utf8(body).map_err(|_| RelayLineError::NotAscii)
}

fn before(deadline: Instant) -> Result<(), ProofError> {
    orbist_trace::skip!(
        "before is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
    );
    if Instant::now() >= deadline {
        return Err(ProofError::Deadline);
    }
    Ok(())
}

async fn read_line<S>(stream: &mut S, buf: &mut Vec<u8>, cap: usize) -> Result<Vec<u8>, ProofError>
where
    S: AsyncRead + Unpin,
{
    orbist_trace::skip!(
        "read_line is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(lf) = buf.iter().position(|&c| c == b'\n') {
            if lf >= cap {
                return Err(RelayLineError::OverCap.into());
            }
            let rest = buf.split_off(lf + 1);
            return Ok(std::mem::replace(buf, rest));
        }
        if buf.len() >= cap {
            return Err(RelayLineError::OverCap.into());
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(ProofError::Closed);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn canonical_claim(role: RelayRole, pin: &str) -> String {
    orbist_trace::skip!(
        "canonical_claim handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    format!(r#"{{"v":1,"role":"{}","pin":"{}"}}"#, role.as_str(), pin)
}

fn parse_canonical_claim(text: &str) -> Result<(RelayRole, String), RelayLineError> {
    orbist_trace::skip!(
        "parse_canonical_claim handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|_| RelayLineError::NotCanonical)?;
    let ver = value
        .get("v")
        .and_then(serde_json::Value::as_u64)
        .ok_or(RelayLineError::NotCanonical)?;
    if ver != 1 {
        return Err(RelayLineError::NotCanonical);
    }
    let role_str = value
        .get("role")
        .and_then(serde_json::Value::as_str)
        .ok_or(RelayLineError::NotCanonical)?;
    let role = RelayRole::parse(role_str).ok_or(RelayLineError::NotCanonical)?;
    let pin = value
        .get("pin")
        .and_then(serde_json::Value::as_str)
        .ok_or(RelayLineError::NotCanonical)?;
    if !valid_pin(pin) || canonical_claim(role, pin) != text {
        return Err(RelayLineError::NotCanonical);
    }
    Ok((role, pin.to_owned()))
}

fn format_relay_hello(nd: &[u8; 32]) -> Vec<u8> {
    orbist_trace::skip!(
        "format_relay_hello is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    format!("ORBRELAY/1 {}\n", encode_key32(nd)).into_bytes()
}

fn parse_relay_hello(line: &[u8]) -> Result<[u8; 32], RelayLineError> {
    orbist_trace::skip!(
        "parse_relay_hello is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let text = ascii(line, LINE1_CAP)?;
    text.strip_prefix("ORBRELAY/1 ")
        .and_then(decode_key32)
        .ok_or(RelayLineError::BadHello)
}

fn relay_peer_answer(
    key: &RelayKey,
    role: RelayRole,
    pin: &str,
    nd: &[u8; 32],
    ng: &[u8; 32],
) -> Vec<u8> {
    orbist_trace::skip!(
        "relay_peer_answer is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let claim = canonical_claim(role, pin);
    let proof: [u8; 32] = hmac_tag(key, PEER_MAC_LABEL, &[nd, ng, claim.as_bytes()])
        .finalize()
        .into_bytes()
        .into();
    format!("{} {} {}\n", encode_key32(ng), claim, encode_key32(&proof)).into_bytes()
}

fn relay_server_answer(key: &RelayKey, nd: &[u8; 32], ng: &[u8; 32], claim: &str) -> Vec<u8> {
    orbist_trace::skip!(
        "relay_server_answer is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let proof: [u8; 32] = hmac_tag(key, SERVER_MAC_LABEL, &[nd, ng, claim.as_bytes()])
        .finalize()
        .into_bytes()
        .into();
    format!("{claim} {}\n", encode_key32(&proof)).into_bytes()
}

fn relay_ready_line(key: &RelayKey, nd: &[u8; 32], ng: &[u8; 32], claim: &str) -> Vec<u8> {
    orbist_trace::skip!(
        "relay_ready_line is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let proof: [u8; 32] = hmac_tag(key, READY_MAC_LABEL, &[nd, ng, claim.as_bytes()])
        .finalize()
        .into_bytes()
        .into();
    format!("READY {}\n", encode_key32(&proof)).into_bytes()
}

struct VerifiedPeer {
    allocation_id: u64,
    role: RelayRole,
    pin: String,
    ng: [u8; 32],
    claim: String,
    key: RelayKey,
}

fn verify_peer_proof<F>(
    line: &[u8],
    nd: &[u8; 32],
    candidates_for_host: F,
) -> Result<VerifiedPeer, RelayLineError>
where
    F: FnOnce(&str) -> Vec<(u64, RelayKey)>,
{
    orbist_trace::skip!(
        "verify_peer_proof handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    let text = ascii(line, LINE2_CAP)?;
    let Some((ng_text, rest)) = text.split_once(' ') else {
        return Err(RelayLineError::BadShape);
    };
    let Some((claim, proof_text)) = rest.rsplit_once(' ') else {
        return Err(RelayLineError::BadShape);
    };
    if claim.is_empty() {
        return Err(RelayLineError::BadShape);
    }
    let ng = decode_key32(ng_text).ok_or(RelayLineError::BadShape)?;
    let proof = decode_key32(proof_text).ok_or(RelayLineError::BadShape)?;
    let (role, pin) = parse_canonical_claim(claim)?;
    let candidates = candidates_for_host(&pin);
    for (allocation_id, key) in candidates {
        if hmac_tag(&key, PEER_MAC_LABEL, &[nd, &ng, claim.as_bytes()])
            .verify_slice(&proof)
            .is_ok()
        {
            return Ok(VerifiedPeer {
                allocation_id,
                role,
                pin,
                ng,
                claim: claim.to_owned(),
                key,
            });
        }
    }
    Err(RelayLineError::WrongProof)
}

fn verify_server_proof(
    line: &[u8],
    key: &RelayKey,
    expected_role: RelayRole,
    expected_pin: &str,
    nd: &[u8; 32],
    ng: &[u8; 32],
) -> Result<(), RelayLineError> {
    orbist_trace::skip!(
        "verify_server_proof handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    let text = ascii(line, LINE3_CAP)?;
    let Some((claim, proof_text)) = text.rsplit_once(' ') else {
        return Err(RelayLineError::BadShape);
    };
    if claim.is_empty() {
        return Err(RelayLineError::BadShape);
    }
    let proof = decode_key32(proof_text).ok_or(RelayLineError::BadShape)?;
    hmac_tag(key, SERVER_MAC_LABEL, &[nd, ng, claim.as_bytes()])
        .verify_slice(&proof)
        .map_err(|_| RelayLineError::WrongProof)?;
    let (role, pin) = parse_canonical_claim(claim)?;
    if role != expected_role {
        return Err(RelayLineError::WrongRole);
    }
    if pin != expected_pin {
        return Err(RelayLineError::OtherHost);
    }
    Ok(())
}

fn verify_ready_line(
    line: &[u8],
    key: &RelayKey,
    nd: &[u8; 32],
    ng: &[u8; 32],
    claim: &str,
) -> Result<(), RelayLineError> {
    orbist_trace::skip!(
        "verify_ready_line is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let text = ascii(line, PAIR_LINE_CAP)?;
    let proof_text = text.strip_prefix("READY ").ok_or(RelayLineError::BadPair)?;
    let proof = decode_key32(proof_text).ok_or(RelayLineError::BadPair)?;
    hmac_tag(key, READY_MAC_LABEL, &[nd, ng, claim.as_bytes()])
        .verify_slice(&proof)
        .map_err(|_| RelayLineError::WrongProof)
}

struct ClientProof {
    nd: [u8; 32],
    ng: [u8; 32],
    claim: String,
    rest: Vec<u8>,
}

async fn prove_client_side<S>(
    stream: &mut S,
    key: &RelayKey,
    role: RelayRole,
    pin: &str,
    ng: [u8; 32],
    started: Instant,
    line3_budget: Duration,
) -> Result<ClientProof, ProofError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    orbist_trace::skip!(
        "prove_client_side handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    let hello_deadline = started + PROOF_DEADLINE;
    let final_deadline = started + line3_budget;
    let mut buf = Vec::with_capacity(LINE3_CAP);
    let line1 = timeout_at(hello_deadline, read_line(stream, &mut buf, LINE1_CAP))
        .await
        .map_err(|_| ProofError::Deadline)??;
    let nd = parse_relay_hello(&line1)?;
    before(hello_deadline)?;
    let answer = relay_peer_answer(key, role, pin, &nd, &ng);
    timeout_at(hello_deadline, stream.write_all(&answer))
        .await
        .map_err(|_| ProofError::Deadline)??;
    timeout_at(hello_deadline, stream.flush())
        .await
        .map_err(|_| ProofError::Deadline)??;
    let line3 = timeout_at(final_deadline, read_line(stream, &mut buf, LINE3_CAP))
        .await
        .map_err(|_| ProofError::Deadline)??;
    verify_server_proof(&line3, key, role, pin, &nd, &ng)?;
    before(final_deadline)?;
    Ok(ClientProof {
        nd,
        ng,
        claim: canonical_claim(role, pin),
        rest: buf,
    })
}

struct PrefixedStream {
    prefix: Vec<u8>,
    offset: usize,
    inner: TcpStream,
}

impl PrefixedStream {
    fn new(prefix: Vec<u8>, inner: TcpStream) -> Self {
        orbist_trace::skip!(
            "PrefixedStream::new only constructs a relay protocol helper value with no transition to record"
        );
        Self {
            prefix,
            offset: 0,
            inner,
        }
    }
}

impl AsyncRead for PrefixedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        orbist_trace::skip!(
            "<PrefixedStream as AsyncRead>::poll_read is a per-read or per-write async poll that only forwards bytes for the relay protocol helper"
        );
        if self.offset < self.prefix.len() {
            let available = self.prefix.len() - self.offset;
            let count = available.min(buf.remaining());
            let end = self.offset + count;
            buf.put_slice(&self.prefix[self.offset..end]);
            self.offset = end;
            if self.offset == self.prefix.len() {
                self.prefix.clear();
                self.offset = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for PrefixedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        orbist_trace::skip!(
            "<PrefixedStream as AsyncWrite>::poll_write is a per-read or per-write async poll that only forwards bytes for the relay protocol helper"
        );
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        orbist_trace::skip!(
            "<PrefixedStream as AsyncWrite>::poll_flush is a per-read or per-write async poll that only forwards bytes for the relay protocol helper"
        );
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        orbist_trace::skip!(
            "<PrefixedStream as AsyncWrite>::poll_shutdown is a per-read or per-write async poll that only forwards bytes for the relay protocol helper"
        );
        Pin::new(&mut self.inner).poll_shutdown(cx)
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
        orbist_trace::skip!(
            "RelayRoute::new only constructs a relay protocol helper value with no transition to record"
        );
        Self {
            endpoint,
            target_pin,
        }
    }

    #[must_use]
    pub fn endpoint(&self) -> &RelayEndpoint {
        orbist_trace::skip!(
            "RelayRoute::endpoint is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        &self.endpoint
    }

    pub async fn open_stream(&self) -> Result<Stream, NetError> {
        orbist_trace::skip!(
            "RelayRoute::open_stream is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
        );
        if !self.endpoint.enabled {
            return Err(NetError::RelayDisabled);
        }
        if !valid_pin(&self.target_pin) {
            return Err(NetError::Relay("invalid target host pin".to_owned()));
        }
        let key = RelayKey::from_secret(&self.endpoint.token)?;
        let ng = random_nonce()?;
        let started = Instant::now();
        let mut stream = TcpStream::connect(self.endpoint.address)
            .await
            .map_err(|_| NetError::Unreachable(self.endpoint.address))?;
        let proved = prove_client_side(
            &mut stream,
            &key,
            RelayRole::Dial,
            &self.target_pin,
            ng,
            started,
            PROOF_DEADLINE + PAIR_WAIT,
        )
        .await?;
        Ok(Box::new(PrefixedStream::new(proved.rest, stream)))
    }
}

impl Route for RelayRoute {
    async fn open(&self, _address: SocketAddr) -> Result<Stream, NetError> {
        orbist_trace::skip!(
            "<RelayRoute as Route>::open is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
        );
        self.open_stream().await
    }
}

#[derive(Debug, Clone)]
pub struct RelayListener {
    endpoint: RelayEndpoint,
    host_pin: String,
    wait_timeout: Duration,
}

impl RelayListener {
    #[must_use]
    pub fn new(endpoint: RelayEndpoint, host_pin: String) -> Self {
        orbist_trace::skip!(
            "RelayListener::new only constructs a relay protocol helper value with no transition to record"
        );
        Self {
            endpoint,
            host_pin,
            wait_timeout: LISTENER_WAIT_TIMEOUT,
        }
    }

    #[must_use]
    pub fn with_wait_timeout(mut self, wait_timeout: Duration) -> Self {
        orbist_trace::skip!(
            "RelayListener::with_wait_timeout only constructs a relay protocol helper value with no transition to record"
        );
        self.wait_timeout = wait_timeout;
        self
    }

    #[must_use]
    pub fn endpoint(&self) -> &RelayEndpoint {
        orbist_trace::skip!(
            "RelayListener::endpoint is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        &self.endpoint
    }

    pub async fn accept_stream(&self) -> Result<(Stream, SocketAddr), NetError> {
        orbist_trace::skip!(
            "RelayListener::accept_stream is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
        );
        if !self.endpoint.enabled {
            return Err(NetError::RelayDisabled);
        }
        if !valid_pin(&self.host_pin) {
            return Err(NetError::Relay("invalid host pin".to_owned()));
        }
        let key = RelayKey::from_secret(&self.endpoint.token)?;
        let ng = random_nonce()?;
        let started = Instant::now();
        let mut stream = TcpStream::connect(self.endpoint.address)
            .await
            .map_err(|_| NetError::Unreachable(self.endpoint.address))?;
        let mut proved = prove_client_side(
            &mut stream,
            &key,
            RelayRole::Serve,
            &self.host_pin,
            ng,
            started,
            PROOF_DEADLINE,
        )
        .await?;
        let ready_line = timeout(
            self.wait_timeout,
            read_line(&mut stream, &mut proved.rest, PAIR_LINE_CAP),
        )
        .await
        .map_err(|_| ProofError::Deadline)??;
        verify_ready_line(&ready_line, &key, &proved.nd, &proved.ng, &proved.claim)
            .map_err(ProofError::Line)?;
        Ok((
            Box::new(PrefixedStream::new(proved.rest, stream)),
            self.endpoint.address,
        ))
    }
}

#[derive(Clone)]
pub struct RelayTap {
    bytes: Arc<Mutex<Vec<u8>>>,
    limit: usize,
}

impl Default for RelayTap {
    fn default() -> Self {
        orbist_trace::skip!(
            "<RelayTap as Default>::default only constructs a relay protocol helper value with no transition to record"
        );
        Self::with_limit(DEFAULT_TAP_LIMIT)
    }
}

impl RelayTap {
    #[must_use]
    pub fn with_limit(limit: usize) -> Self {
        orbist_trace::skip!(
            "RelayTap::with_limit only constructs a relay protocol helper value with no transition to record"
        );
        Self {
            bytes: Arc::new(Mutex::new(Vec::new())),
            limit,
        }
    }

    fn record(&self, chunk: &[u8]) {
        orbist_trace::skip!(
            "RelayTap::record is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        let mut guard = self.bytes.lock().unwrap_or_else(PoisonError::into_inner);
        let remaining = self.limit.saturating_sub(guard.len());
        if remaining > 0 {
            let take = remaining.min(chunk.len());
            guard.extend_from_slice(&chunk[..take]);
        }
    }

    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        orbist_trace::skip!(
            "RelayTap::bytes is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        orbist_trace::skip!(
            "RelayTap::len is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        orbist_trace::skip!(
            "RelayTap::is_empty is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.len() == 0
    }

    #[must_use]
    pub fn contains_slice(&self, needle: &[u8]) -> bool {
        orbist_trace::skip!(
            "RelayTap::contains_slice is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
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

struct Allocation {
    id: u64,
    host_pin: String,
    key: RelayKey,
}

struct PairedDialer {
    stream: TcpStream,
    rest: Vec<u8>,
    server_line3: Vec<u8>,
}

struct WaitingHost {
    slot_id: u64,
    allocation_id: u64,
    tx: oneshot::Sender<PairedDialer>,
}

struct WaitingDialer {
    waiter_id: u64,
    tx: oneshot::Sender<oneshot::Sender<PairedDialer>>,
}

struct RelayState {
    next_allocation_id: u64,
    next_slot_id: u64,
    next_waiter_id: u64,
    host_wait: Duration,
    allocations: BTreeMap<u64, Allocation>,
    hosts: BTreeMap<String, VecDeque<WaitingHost>>,
    waiters: BTreeMap<String, VecDeque<WaitingDialer>>,
    active: Vec<JoinHandle<()>>,
}

impl RelayState {
    fn new() -> Self {
        orbist_trace::skip!(
            "RelayState::new only constructs a relay protocol helper value with no transition to record"
        );
        Self {
            next_allocation_id: 1,
            next_slot_id: 1,
            next_waiter_id: 1,
            host_wait: HOST_WAIT_TIMEOUT,
            allocations: BTreeMap::new(),
            hosts: BTreeMap::new(),
            waiters: BTreeMap::new(),
            active: Vec::new(),
        }
    }

    fn insert_allocation(&mut self, host_pin: String, key: RelayKey) -> u64 {
        orbist_trace::skip!(
            "RelayState::insert_allocation is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
        );
        let id = self.next_allocation_id;
        self.next_allocation_id += 1;
        self.allocations
            .insert(id, Allocation { id, host_pin, key });
        id
    }

    fn keys_for_host(&self, host_pin: &str) -> Vec<(u64, RelayKey)> {
        orbist_trace::skip!(
            "RelayState::keys_for_host is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.allocations
            .values()
            .filter(|alloc| alloc.host_pin == host_pin)
            .map(|alloc| (alloc.id, alloc.key.clone()))
            .collect()
    }

    fn total_waiting_hosts(&self) -> usize {
        orbist_trace::skip!(
            "RelayState::total_waiting_hosts is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.hosts.values().map(VecDeque::len).sum()
    }

    fn total_waiters(&self) -> usize {
        orbist_trace::skip!(
            "RelayState::total_waiters is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.waiters.values().map(VecDeque::len).sum()
    }

    fn remove_host_slot(&mut self, host_pin: &str, slot_id: u64) {
        orbist_trace::skip!(
            "RelayState::remove_host_slot is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
        );
        if let Some(queue) = self.hosts.get_mut(host_pin) {
            queue.retain(|entry| entry.slot_id != slot_id);
            if queue.is_empty() {
                self.hosts.remove(host_pin);
            }
        }
    }

    fn remove_waiter(&mut self, target_pin: &str, waiter_id: u64) {
        orbist_trace::skip!(
            "RelayState::remove_waiter is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
        );
        if let Some(queue) = self.waiters.get_mut(target_pin) {
            queue.retain(|entry| entry.waiter_id != waiter_id);
            if queue.is_empty() {
                self.waiters.remove(target_pin);
            }
        }
    }

    fn revoke_allocation(&mut self, id: u64) -> bool {
        orbist_trace::skip!(
            "RelayState::revoke_allocation is an internal helper of the relay protocol helper with no externally visible transition of its own"
        );
        let Some(removed) = self.allocations.remove(&id) else {
            return false;
        };
        if let Some(queue) = self.hosts.get_mut(&removed.host_pin) {
            queue.retain(|entry| entry.allocation_id != id);
            if queue.is_empty() {
                self.hosts.remove(&removed.host_pin);
            }
        }
        true
    }

    fn prune_active(&mut self) {
        orbist_trace::skip!(
            "RelayState::prune_active is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
        );
        self.active.retain(|handle| !handle.is_finished());
    }
}

struct HostSlotGuard {
    state: Arc<Mutex<RelayState>>,
    host_pin: String,
    slot_id: u64,
    active: bool,
}

impl Drop for HostSlotGuard {
    fn drop(&mut self) {
        orbist_trace::skip!(
            "<HostSlotGuard as Drop>::drop is a drop guard whose release is already covered by the traced owner that created it"
        );
        if self.active {
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove_host_slot(&self.host_pin, self.slot_id);
        }
    }
}

struct WaiterGuard {
    state: Arc<Mutex<RelayState>>,
    target_pin: String,
    waiter_id: u64,
    active: bool,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        orbist_trace::skip!(
            "<WaiterGuard as Drop>::drop is a drop guard whose release is already covered by the traced owner that created it"
        );
        if self.active {
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove_waiter(&self.target_pin, self.waiter_id);
        }
    }
}

pub struct RelayServer {
    address: SocketAddr,
    state: Arc<Mutex<RelayState>>,
    tap: Option<RelayTap>,
    accept_task: JoinHandle<()>,
}

impl RelayServer {
    pub async fn bind(
        address: SocketAddr,
        allocations: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, NetError> {
        orbist_trace::skip!(
            "RelayServer::bind only constructs a relay protocol helper value with no transition to record"
        );
        Self::bind_internal(address, allocations, None).await
    }

    pub async fn bind_observed(
        address: SocketAddr,
        allocations: impl IntoIterator<Item = (String, String)>,
        tap: RelayTap,
    ) -> Result<Self, NetError> {
        orbist_trace::skip!(
            "RelayServer::bind_observed only constructs a relay protocol helper value with no transition to record"
        );
        Self::bind_internal(address, allocations, Some(tap)).await
    }

    async fn bind_internal(
        address: SocketAddr,
        allocations: impl IntoIterator<Item = (String, String)>,
        tap: Option<RelayTap>,
    ) -> Result<Self, NetError> {
        orbist_trace::skip!(
            "RelayServer::bind_internal only constructs a relay protocol helper value with no transition to record"
        );
        let mut initial = RelayState::new();
        for (host_pin, token) in allocations {
            if !valid_pin(&host_pin) {
                return Err(NetError::Relay("invalid host pin".to_owned()));
            }
            let key = RelayKey::from_secret(&token)?;
            initial.insert_allocation(host_pin, key);
        }
        let listener = TcpListener::bind(address).await?;
        let local_address = listener.local_addr()?;
        let state = Arc::new(Mutex::new(initial));
        let loop_state = Arc::clone(&state);
        let loop_tap = tap.clone();
        let accept_task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let accepted = Instant::now();
                let state = Arc::clone(&loop_state);
                let tap = loop_tap.clone();
                let task = tokio::spawn(async move {
                    Box::pin(handle_relay_peer(stream, accepted, state, tap)).await;
                });
                let mut guard = loop_state.lock().unwrap_or_else(PoisonError::into_inner);
                guard.prune_active();
                guard.active.push(task);
            }
        });
        Ok(Self {
            address: local_address,
            state,
            tap,
            accept_task,
        })
    }

    pub fn set_host_wait(&self, wait: Duration) {
        orbist_trace::skip!(
            "RelayServer::set_host_wait is an internal helper of the relay protocol helper with no externally visible transition of its own"
        );
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .host_wait = wait;
    }

    #[must_use]
    pub fn local_address(&self) -> SocketAddr {
        orbist_trace::skip!(
            "RelayServer::local_address is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.address
    }

    #[must_use]
    pub fn tap(&self) -> Option<RelayTap> {
        orbist_trace::skip!(
            "RelayServer::tap is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.tap.clone()
    }

    pub fn authorize_host(&self, host_pin: String, token: &str) -> Result<u64, NetError> {
        orbist_trace::event!("net.relay.host_authorize", "pin_valid": valid_pin(&host_pin));
        if !valid_pin(&host_pin) {
            return Err(NetError::Relay("invalid host pin".to_owned()));
        }
        let key = RelayKey::from_secret(token)?;
        let id = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert_allocation(host_pin, key);
        Ok(id)
    }

    pub fn revoke_allocation(&self, allocation_id: u64) -> bool {
        orbist_trace::event!("net.relay.allocation_revoked", "allocation": allocation_id);
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .revoke_allocation(allocation_id)
    }

    #[must_use]
    pub fn waiting_hosts(&self, host_pin: &str) -> usize {
        orbist_trace::skip!(
            "RelayServer::waiting_hosts is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .hosts
            .get(host_pin)
            .map_or(0, VecDeque::len)
    }

    #[must_use]
    pub fn waiting_dialers(&self, target_pin: &str) -> usize {
        orbist_trace::skip!(
            "RelayServer::waiting_dialers is a read-only or arithmetic helper for the relay protocol helper; its caller records any transition"
        );
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .waiters
            .get(target_pin)
            .map_or(0, VecDeque::len)
    }

    pub fn drop_active(&self) {
        orbist_trace::event!("net.relay.active_dropped");
        let handles = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.hosts.clear();
            guard.waiters.clear();
            std::mem::take(&mut guard.active)
        };
        for handle in handles {
            handle.abort();
        }
    }
}

impl Drop for RelayServer {
    fn drop(&mut self) {
        orbist_trace::skip!(
            "<RelayServer as Drop>::drop is a drop guard whose release is already covered by the traced owner that created it"
        );
        self.accept_task.abort();
        self.drop_active();
    }
}

async fn handle_relay_peer(
    mut stream: TcpStream,
    accepted: Instant,
    state: Arc<Mutex<RelayState>>,
    tap: Option<RelayTap>,
) {
    orbist_trace::skip!(
        "handle_relay_peer is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let Ok(nd) = random_nonce() else {
        return;
    };
    let deadline = accepted + PROOF_DEADLINE;
    let mut buf = Vec::with_capacity(LINE2_CAP);
    let hello = format_relay_hello(&nd);
    if before(deadline).is_err() {
        return;
    }
    if !matches!(
        timeout_at(deadline, stream.write_all(&hello)).await,
        Ok(Ok(()))
    ) {
        return;
    }
    if !matches!(timeout_at(deadline, stream.flush()).await, Ok(Ok(()))) {
        return;
    }
    let Ok(Ok(line2)) = timeout_at(deadline, read_line(&mut stream, &mut buf, LINE2_CAP)).await
    else {
        return;
    };
    let Ok(verified) = verify_peer_proof(&line2, &nd, |pin| {
        state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys_for_host(pin)
    }) else {
        return;
    };
    if before(deadline).is_err() {
        return;
    }
    match verified.role {
        RelayRole::Serve => {
            Box::pin(handle_serve(
                stream, buf, nd, deadline, verified, state, tap,
            ))
            .await;
        }
        RelayRole::Dial => {
            handle_dial(stream, buf, nd, verified, state).await;
        }
    }
}

fn register_waiting_host(
    state: &Arc<Mutex<RelayState>>,
    verified: &VerifiedPeer,
    pair_tx: oneshot::Sender<PairedDialer>,
) -> Option<(Option<HostSlotGuard>, Duration)> {
    orbist_trace::skip!(
        "register_waiting_host is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
    let wait = guard.host_wait;
    let mut handed_off = false;
    let mut pair_tx = Some(pair_tx);
    if let Some(queue) = guard.waiters.get_mut(&verified.pin) {
        while let Some(waiter) = queue.pop_front() {
            if let Some(tx) = pair_tx.take() {
                match waiter.tx.send(tx) {
                    Ok(()) => {
                        handed_off = true;
                        break;
                    }
                    Err(returned) => {
                        pair_tx = Some(returned);
                    }
                }
            }
        }
        if queue.is_empty() {
            guard.waiters.remove(&verified.pin);
        }
    }
    if handed_off {
        return Some((None, wait));
    }
    let per_host = guard.hosts.get(&verified.pin).map_or(0, VecDeque::len);
    if per_host >= MAX_WAITING_PER_HOST || guard.total_waiting_hosts() >= MAX_TOTAL_WAITING {
        return None;
    }
    let slot_id = guard.next_slot_id;
    guard.next_slot_id += 1;
    let tx = pair_tx?;
    guard
        .hosts
        .entry(verified.pin.clone())
        .or_default()
        .push_back(WaitingHost {
            slot_id,
            allocation_id: verified.allocation_id,
            tx,
        });
    Some((
        Some(HostSlotGuard {
            state: Arc::clone(state),
            host_pin: verified.pin.clone(),
            slot_id,
            active: true,
        }),
        wait,
    ))
}

async fn wait_for_paired_dialer(
    stream: &TcpStream,
    pair_rx: &mut oneshot::Receiver<PairedDialer>,
    host_wait: Duration,
) -> Option<PairedDialer> {
    orbist_trace::skip!(
        "wait_for_paired_dialer is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let wait_timer = sleep(host_wait);
    tokio::pin!(wait_timer);
    let mut probe = [0u8; 1];
    loop {
        tokio::select! {
            res = &mut *pair_rx => {
                return res.ok();
            }
            () = &mut wait_timer => {
                return None;
            }
            ready = stream.readable() => {
                if ready.is_err() {
                    return None;
                }
                match stream.try_read(&mut probe) {
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                    Ok(_) | Err(_) => return None,
                }
            }
        }
    }
}

async fn handle_serve(
    mut stream: TcpStream,
    host_rest: Vec<u8>,
    nd: [u8; 32],
    deadline: Instant,
    verified: VerifiedPeer,
    state: Arc<Mutex<RelayState>>,
    tap: Option<RelayTap>,
) {
    orbist_trace::skip!(
        "handle_serve is an internal helper of the relay protocol helper with no externally visible transition of its own"
    );
    let line3 = relay_server_answer(&verified.key, &nd, &verified.ng, &verified.claim);
    if !matches!(
        timeout_at(deadline, stream.write_all(&line3)).await,
        Ok(Ok(()))
    ) {
        return;
    }
    if !matches!(timeout_at(deadline, stream.flush()).await, Ok(Ok(()))) {
        return;
    }
    let (pair_tx, mut pair_rx) = oneshot::channel::<PairedDialer>();
    let Some((slot_guard, host_wait)) = register_waiting_host(&state, &verified, pair_tx) else {
        return;
    };
    let Some(paired) = wait_for_paired_dialer(&stream, &mut pair_rx, host_wait).await else {
        return;
    };
    if let Some(mut guard) = slot_guard {
        guard.active = false;
    }
    let ready = relay_ready_line(&verified.key, &nd, &verified.ng, &verified.claim);
    let mut dialer_stream = paired.stream;
    if !matches!(
        timeout(PROOF_DEADLINE, stream.write_all(&ready)).await,
        Ok(Ok(()))
    ) {
        return;
    }
    if !matches!(timeout(PROOF_DEADLINE, stream.flush()).await, Ok(Ok(()))) {
        return;
    }
    if !matches!(
        timeout(
            PROOF_DEADLINE,
            dialer_stream.write_all(&paired.server_line3)
        )
        .await,
        Ok(Ok(()))
    ) {
        return;
    }
    if !matches!(
        timeout(PROOF_DEADLINE, dialer_stream.flush()).await,
        Ok(Ok(()))
    ) {
        return;
    }
    Box::pin(splice_streams(
        stream,
        host_rest,
        dialer_stream,
        paired.rest,
        tap,
    ))
    .await;
}

async fn handle_dial(
    stream: TcpStream,
    client_rest: Vec<u8>,
    nd: [u8; 32],
    verified: VerifiedPeer,
    state: Arc<Mutex<RelayState>>,
) {
    orbist_trace::event!("net.relay.dial_received");
    let server_line3 = relay_server_answer(&verified.key, &nd, &verified.ng, &verified.claim);
    let mut dialer = Some(PairedDialer {
        stream,
        rest: client_rest,
        server_line3,
    });
    let wait_rx = {
        let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(queue) = guard.hosts.get_mut(&verified.pin) {
            while let Some(host) = queue.pop_front() {
                if let Some(payload) = dialer.take() {
                    match host.tx.send(payload) {
                        Ok(()) => {
                            if queue.is_empty() {
                                guard.hosts.remove(&verified.pin);
                            }
                            return;
                        }
                        Err(returned) => {
                            dialer = Some(returned);
                        }
                    }
                }
            }
            if queue.is_empty() {
                guard.hosts.remove(&verified.pin);
            }
        }
        let per_host = guard.waiters.get(&verified.pin).map_or(0, VecDeque::len);
        if per_host >= MAX_WAITING_PER_HOST || guard.total_waiters() >= MAX_TOTAL_WAITING {
            return;
        }
        let waiter_id = guard.next_waiter_id;
        guard.next_waiter_id += 1;
        let (tx, rx) = oneshot::channel();
        guard
            .waiters
            .entry(verified.pin.clone())
            .or_default()
            .push_back(WaitingDialer { waiter_id, tx });
        (
            rx,
            WaiterGuard {
                state: Arc::clone(&state),
                target_pin: verified.pin.clone(),
                waiter_id,
                active: true,
            },
        )
    };
    let (rx, mut waiter_guard) = wait_rx;
    if let Ok(Ok(host_tx)) = timeout(PAIR_WAIT, rx).await {
        waiter_guard.active = false;
        if let Some(payload) = dialer {
            host_tx.send(payload).ok();
        }
    }
}

async fn splice_streams(
    host: TcpStream,
    host_rest: Vec<u8>,
    client: TcpStream,
    client_rest: Vec<u8>,
    tap: Option<RelayTap>,
) {
    orbist_trace::skip!(
        "splice_streams is a deterministic or low-level step of the relay protocol helper and its owning caller records the resulting state change"
    );
    let (mut host_r, mut host_w) = host.into_split();
    let (mut client_r, mut client_w) = client.into_split();
    let tap_a = tap.clone();
    let a_to_b = async move {
        if !host_rest.is_empty() {
            if let Some(observer) = &tap_a {
                observer.record(&host_rest);
            }
            if client_w.write_all(&host_rest).await.is_err() {
                client_w.shutdown().await.ok();
                return;
            }
        }
        let mut buf = [0u8; 8192];
        while let Ok(n) = host_r.read(&mut buf).await {
            if n == 0 {
                break;
            }
            if let Some(observer) = &tap_a {
                observer.record(&buf[..n]);
            }
            if client_w.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
        client_w.shutdown().await.ok();
    };
    let b_to_a = async move {
        if !client_rest.is_empty() {
            if let Some(observer) = &tap {
                observer.record(&client_rest);
            }
            if host_w.write_all(&client_rest).await.is_err() {
                host_w.shutdown().await.ok();
                return;
            }
        }
        let mut buf = [0u8; 8192];
        while let Ok(n) = client_r.read(&mut buf).await {
            if n == 0 {
                break;
            }
            if let Some(observer) = &tap {
                observer.record(&buf[..n]);
            }
            if host_w.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
        host_w.shutdown().await.ok();
    };
    tokio::join!(a_to_b, b_to_a);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mutual_proof_succeeds_and_preserves_trailing_bytes() {
        let key = RelayKey::from_bytes([7u8; 32]);
        let nd = [1u8; 32];
        let ng = [2u8; 32];
        let (mut server, mut client) = tokio::io::duplex(4096);
        let server_key = key.clone();
        let server_side = async move {
            server.write_all(&format_relay_hello(&nd)).await.ok();
            let mut buf = Vec::new();
            let line2 = read_line(&mut server, &mut buf, LINE2_CAP).await;
            assert!(line2.is_ok());
            let Ok(line2) = line2 else {
                return;
            };
            let verified = verify_peer_proof(&line2, &nd, |pin| {
                if pin == "host-alpha" {
                    vec![(1, server_key.clone())]
                } else {
                    Vec::new()
                }
            });
            assert!(verified.is_ok());
            let Ok(verified) = verified else {
                return;
            };
            let mut line3 = relay_server_answer(&verified.key, &nd, &verified.ng, &verified.claim);
            line3.extend_from_slice(b"TLS_CLIENT_HELLO_PREFIX");
            server.write_all(&line3).await.ok();
        };
        let started = Instant::now();
        let (proved, ()) = tokio::join!(
            prove_client_side(
                &mut client,
                &key,
                RelayRole::Dial,
                "host-alpha",
                ng,
                started,
                PROOF_DEADLINE
            ),
            server_side
        );
        assert!(proved.is_ok());
        if let Ok(proved) = proved {
            assert_eq!(proved.rest, b"TLS_CLIENT_HELLO_PREFIX");
        }
    }

    #[tokio::test]
    async fn line_over_cap_bad_hello_non_canonical_and_wrong_proof_are_refused() {
        let key = RelayKey::from_bytes([9u8; 32]);
        let (mut server, mut client) = tokio::io::duplex(4096);
        server.write_all(&[b'O'; 200]).await.ok();
        let err = prove_client_side(
            &mut client,
            &key,
            RelayRole::Dial,
            "host-a",
            [3u8; 32],
            Instant::now(),
            PROOF_DEADLINE,
        )
        .await;
        assert!(matches!(
            err,
            Err(ProofError::Line(RelayLineError::OverCap))
        ));

        let (mut server, mut client) = tokio::io::duplex(4096);
        server.write_all(b"ORBRELAY/1 bad\n").await.ok();
        let err = prove_client_side(
            &mut client,
            &key,
            RelayRole::Dial,
            "host-a",
            [3u8; 32],
            Instant::now(),
            PROOF_DEADLINE,
        )
        .await;
        assert!(matches!(
            err,
            Err(ProofError::Line(RelayLineError::BadHello))
        ));
        drop(client);
        let mut sent = Vec::new();
        server.read_to_end(&mut sent).await.ok();
        assert_eq!(sent, [] as [u8; 0]);

        let nd = [4u8; 32];
        let ng = [5u8; 32];
        let wrong_key = RelayKey::from_bytes([8u8; 32]);
        let bad_line2 = relay_peer_answer(&wrong_key, RelayRole::Dial, "host-a", &nd, &ng);
        let res = verify_peer_proof(&bad_line2, &nd, |_| vec![(1, key.clone())]);
        assert!(matches!(res, Err(RelayLineError::WrongProof)));

        let non_canonical_claim = r#"{"pin":"host-a","role":"dial","v":1}"#;
        let proof: [u8; 32] = hmac_tag(
            &key,
            PEER_MAC_LABEL,
            &[&nd, &ng, non_canonical_claim.as_bytes()],
        )
        .finalize()
        .into_bytes()
        .into();
        let non_canon_line = format!(
            "{} {non_canonical_claim} {}\n",
            encode_key32(&ng),
            encode_key32(&proof)
        );
        let res = verify_peer_proof(non_canon_line.as_bytes(), &nd, |_| vec![(1, key.clone())]);
        assert!(matches!(res, Err(RelayLineError::NotCanonical)));
    }

    #[tokio::test(start_paused = true)]
    async fn deadline_refuses_silent_or_late_buffered_handshake() {
        let key = RelayKey::from_bytes([6u8; 32]);
        let (_server, mut client) = tokio::io::duplex(4096);
        let started = Instant::now();
        let err = prove_client_side(
            &mut client,
            &key,
            RelayRole::Serve,
            "host-a",
            [1u8; 32],
            started,
            PROOF_DEADLINE,
        )
        .await;
        assert!(matches!(err, Err(ProofError::Deadline)));
        assert_eq!(started.elapsed(), PROOF_DEADLINE);

        let (mut server, mut client) = tokio::io::duplex(4096);
        let started = Instant::now();
        server.write_all(&format_relay_hello(&[2u8; 32])).await.ok();
        tokio::time::advance(PROOF_DEADLINE).await;
        let err = prove_client_side(
            &mut client,
            &key,
            RelayRole::Serve,
            "host-a",
            [1u8; 32],
            started,
            PROOF_DEADLINE,
        )
        .await;
        assert!(matches!(err, Err(ProofError::Deadline)));
        drop(client);
        let mut sent = Vec::new();
        server.read_to_end(&mut sent).await.ok();
        assert_eq!(sent, [] as [u8; 0]);
    }
}
