use std::{
    collections::HashSet,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};

mod retry;
#[cfg(test)]
mod tests;

pub use retry::{
    CLOCK_JUMP_THRESHOLD, PeerRetryOwner, ProbeAction, ProbeOutcome, REOPEN_BURST, RetryDecision,
    WakeAction, WakeReason, detect_clock_jump, jitter_sample,
};

const RETRY_BASE: Duration = Duration::from_millis(1_000);
const RETRY_MAX: Duration = Duration::from_millis(300_000);
pub const ESTABLISHED_RECONNECT_MIN: Duration = Duration::from_millis(500);
pub const ESTABLISHED_RECONNECT_MAX: Duration = Duration::from_millis(2_500);

#[must_use]
pub fn established_reconnect_delay(random: f64) -> Duration {
    orbist_trace::skip!(
        "established_reconnect_delay is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let r = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    let min_ms = ESTABLISHED_RECONNECT_MIN.as_secs_f64() * 1_000.0;
    let span_ms = ESTABLISHED_RECONNECT_MAX
        .saturating_sub(ESTABLISHED_RECONNECT_MIN)
        .as_secs_f64()
        * 1_000.0;
    Duration::from_secs_f64((min_ms + span_ms * r).round() / 1_000.0)
}

#[must_use]
pub fn retry_delay(failures: f64, random: f64, established: bool) -> Duration {
    orbist_trace::skip!(
        "retry_delay is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let step = if failures.is_nan() || failures <= 0.0 {
        0
    } else if failures >= 9.0 {
        9
    } else {
        (1_u32..9)
            .rev()
            .find(|&n| failures >= f64::from(n))
            .unwrap_or(0)
    };
    let r = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    if established && step == 0 {
        return Duration::from_secs_f64((125.0 + 125.0 * r).round() / 1_000.0);
    }
    let ceiling = RETRY_MAX
        .min(RETRY_BASE * 2_u32.pow(step + 1))
        .as_secs_f64()
        * 1_000.0;
    Duration::from_secs_f64((ceiling / 2.0 + ceiling / 2.0 * r).round() / 1_000.0)
}
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(25);
pub const DIRECT_UPGRADE_INTERVAL: Duration = Duration::from_secs(60);
pub const UPGRADE_JITTER: Duration = Duration::from_secs(5);
pub const UPGRADE_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_DIRECT_HEAD_START_MS: u64 = 100;
pub const DEFAULT_PRIMARY_HEAD_START_MS: u64 = 150;
pub const DEFAULT_FALLBACK_HEAD_START_MS: u64 = 250;

#[must_use]
pub fn shared_direct_candidate(raw: &str) -> Option<SocketAddr> {
    orbist_trace::skip!(
        "shared_direct_candidate is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let addr: SocketAddr = raw.parse().ok()?;
    let private = match addr.ip() {
        std::net::IpAddr::V4(ip) => ip.is_private() || matches!(ip.octets(), [100, 64..=127, _, _]),
        std::net::IpAddr::V6(ip) => ip.is_unique_local() && !raw.contains('%'),
    };
    (private && addr.port() != 0 && addr.to_string() == raw).then_some(addr)
}

fn relay_key(raw: &str) -> Option<String> {
    orbist_trace::skip!(
        "relay_key is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let raw = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("wss://"))?;
    let host = raw.strip_suffix('/').unwrap_or(raw);
    let host = host.strip_suffix(":443").unwrap_or(host);
    if host.len() > 253
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return None;
    }
    Some(format!("https://{}", host.to_ascii_lowercase()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateKind {
    Direct,
    PrimaryRelay,
    SecondaryRelay,
    Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaceCandidate {
    pub url: String,
    pub kind: CandidateKind,
}

pub fn plan_candidates(
    direct: &[String],
    relays: &[String],
    fallback: &[String],
) -> Vec<RaceCandidate> {
    orbist_trace::skip!(
        "plan_candidates is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for u in direct {
        if u.strip_prefix("ws://")
            .and_then(shared_direct_candidate)
            .is_some()
            && seen.insert(u.clone())
        {
            out.push(RaceCandidate {
                url: u.clone(),
                kind: CandidateKind::Direct,
            });
        }
    }
    let mut saved = false;
    for (urls, is_fallback) in [(relays, false), (fallback, true)] {
        if is_fallback && !saved {
            break;
        }
        for u in urls {
            if let Some(url) = relay_key(u)
                && seen.insert(url.clone())
            {
                let kind = if is_fallback {
                    CandidateKind::Fallback
                } else if saved {
                    CandidateKind::SecondaryRelay
                } else {
                    CandidateKind::PrimaryRelay
                };
                out.push(RaceCandidate { url, kind });
                saved = true;
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RaceSchedule {
    pub direct_start_ms: u64,
    pub primary_relay_start_ms: u64,
    pub secondary_relay_start_ms: u64,
    pub fallback_start_ms: u64,
}

#[must_use]
pub fn compute_schedule(
    relay_won_last: bool,
    has_direct: bool,
    relay_count: usize,
    has_fallback: bool,
) -> RaceSchedule {
    orbist_trace::skip!(
        "compute_schedule is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let head_start = if has_direct && !relay_won_last {
        DEFAULT_DIRECT_HEAD_START_MS
    } else {
        0
    };
    let primary_start = head_start;
    let secondary_start = if relay_count > 1 {
        head_start + DEFAULT_PRIMARY_HEAD_START_MS
    } else {
        head_start
    };
    let fallback_start = if has_fallback && relay_count > 0 {
        head_start + DEFAULT_FALLBACK_HEAD_START_MS
    } else {
        0
    };
    RaceSchedule {
        direct_start_ms: 0,
        primary_relay_start_ms: primary_start,
        secondary_relay_start_ms: secondary_start,
        fallback_start_ms: fallback_start,
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    test,
    derive(serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
pub enum RaceEvent {
    DirectWin,
    RelayWin,
    DirectClose {
        code: u16,
    },
    RelayClose {
        code: u16,
    },
    ExplainedRefusal {
        reason: String,
    },
    #[cfg_attr(test, serde(rename = "bad_msg2"))]
    BadMessage2,
    DirectConfirmFail,
    CancelBeforeConfirm,
    CancelAfterConfirm,
    ForgetNode,
    ForgetAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize), serde(rename_all = "snake_case"))]
pub enum RaceOutcome {
    Continue,
    Direct,
    Relay,
    Refused,
    RetryRelayOnly,
    Canceled,
}

#[must_use]
pub fn is_node_refusal_code(code: u16, is_bad_message2: bool) -> bool {
    orbist_trace::skip!(
        "is_node_refusal_code is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
    );
    !is_bad_message2 && (code == 4401 || code == 4400)
}

#[must_use]
pub fn evaluate_race_events(
    initial_relay_won_last: bool,
    events: &[RaceEvent],
) -> (RaceOutcome, bool, bool) {
    orbist_trace::skip!(
        "evaluate_race_events is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let mut relay_won_last = initial_relay_won_last;
    let mut outcome = RaceOutcome::Continue;
    let mut aborted = false;

    for ev in events {
        match ev {
            RaceEvent::ForgetNode | RaceEvent::ForgetAll => {
                relay_won_last = false;
            }
            RaceEvent::DirectWin => {
                relay_won_last = false;
                outcome = RaceOutcome::Direct;
            }
            RaceEvent::RelayWin => {
                relay_won_last = true;
                outcome = RaceOutcome::Relay;
            }
            RaceEvent::DirectClose { .. } | RaceEvent::BadMessage2 => {}
            RaceEvent::RelayClose { code } => {
                if is_node_refusal_code(*code, false) {
                    outcome = RaceOutcome::Refused;
                    aborted = true;
                    break;
                }
            }
            RaceEvent::ExplainedRefusal { .. } => {
                outcome = RaceOutcome::Refused;
                aborted = true;
                break;
            }
            RaceEvent::DirectConfirmFail => {
                outcome = RaceOutcome::RetryRelayOnly;
            }
            RaceEvent::CancelBeforeConfirm | RaceEvent::CancelAfterConfirm => {
                outcome = RaceOutcome::Canceled;
                aborted = true;
                break;
            }
        }
    }
    (outcome, relay_won_last, aborted)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub epoch: u64,
    pub seq: u64,
}

#[derive(Debug)]
pub struct Attempt {
    race: Arc<()>,
    candidate: RaceCandidate,
    after: Option<Cursor>,
    start: Duration,
    deadline: Duration,
}

impl Attempt {
    #[must_use]
    pub fn candidate(&self) -> &RaceCandidate {
        orbist_trace::skip!(
            "Attempt::candidate is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        &self.candidate
    }
    #[must_use]
    pub fn after(&self) -> Option<Cursor> {
        orbist_trace::skip!(
            "Attempt::after is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        self.after
    }
    #[must_use]
    pub fn window(&self) -> (Duration, Duration) {
        orbist_trace::skip!(
            "Attempt::window is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        (self.start, self.deadline)
    }
}

pub struct Link {
    peer: [u8; 32],
    active: Option<RaceCandidate>,
    confirmed: Option<Cursor>,
    relay_won_last: bool,
    race: Arc<()>,
}

impl Link {
    #[must_use]
    pub fn new(peer: [u8; 32]) -> Self {
        orbist_trace::skip!(
            "Link::new only constructs a path scheduling value with no transition to record"
        );
        Self {
            peer,
            active: None,
            confirmed: None,
            relay_won_last: false,
            race: Arc::new(()),
        }
    }

    #[must_use]
    pub fn active(&self) -> Option<&RaceCandidate> {
        orbist_trace::skip!(
            "Link::active is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        self.active.as_ref()
    }
    #[must_use]
    pub fn resume_from(&self) -> Option<Cursor> {
        orbist_trace::skip!(
            "Link::resume_from is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
        );
        self.confirmed
    }

    pub fn race(
        &mut self,
        direct: &[String],
        relays: &[String],
        fallback: &[String],
    ) -> Vec<Attempt> {
        orbist_trace::skip!(
            "Link::race is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
        );
        self.cancel();
        let upgrading = self.active.is_some();
        if upgrading
            && (self.confirmed.is_none()
                || self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.kind == CandidateKind::Direct))
        {
            return Vec::new();
        }
        let candidates = plan_candidates(direct, relays, fallback);
        let has_direct = candidates
            .first()
            .is_some_and(|c| c.kind == CandidateKind::Direct);
        let schedule = compute_schedule(
            self.relay_won_last,
            has_direct,
            candidates
                .iter()
                .filter(|c| {
                    matches!(
                        c.kind,
                        CandidateKind::PrimaryRelay | CandidateKind::SecondaryRelay
                    )
                })
                .count(),
            candidates.iter().any(|c| c.kind == CandidateKind::Fallback),
        );
        candidates
            .into_iter()
            .filter_map(|candidate| {
                let (start, deadline) = if upgrading {
                    let start = match candidate.kind {
                        CandidateKind::Direct => Duration::ZERO,
                        CandidateKind::PrimaryRelay
                            if self.active.as_ref()?.url != candidate.url =>
                        {
                            if has_direct {
                                UPGRADE_TIMEOUT
                            } else {
                                Duration::ZERO
                            }
                        }
                        _ => return None,
                    };
                    (start, start + UPGRADE_TIMEOUT)
                } else {
                    let ms = match candidate.kind {
                        CandidateKind::Direct => schedule.direct_start_ms,
                        CandidateKind::PrimaryRelay => schedule.primary_relay_start_ms,
                        CandidateKind::SecondaryRelay => schedule.secondary_relay_start_ms,
                        CandidateKind::Fallback => schedule.fallback_start_ms,
                    };
                    (Duration::from_millis(ms), OPEN_TIMEOUT)
                };
                Some(Attempt {
                    race: Arc::clone(&self.race),
                    candidate,
                    after: self.confirmed,
                    start,
                    deadline,
                })
            })
            .collect()
    }

    pub fn commit(
        &mut self,
        attempt: Attempt,
        authenticated_peer: [u8; 32],
        accepted: Option<Cursor>,
        elapsed: Duration,
    ) -> bool {
        if !Arc::ptr_eq(&self.race, &attempt.race)
            || authenticated_peer != self.peer
            || !(attempt.start..attempt.deadline).contains(&elapsed)
            || accepted != attempt.after
            || accepted.map(|c| c.epoch) != self.confirmed.map(|c| c.epoch)
        {
            return false;
        }
        orbist_trace::event!("remote.path.direct_commit", "elapsed_ms": elapsed.as_secs_f64() * 1000.0);
        self.cancel();
        self.relay_won_last = attempt.candidate.kind != CandidateKind::Direct;
        self.active = Some(attempt.candidate);
        true
    }

    pub fn caught_up(&mut self, cursor: Cursor) -> bool {
        orbist_trace::skip!(
            "Link::caught_up is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
        );
        if self.active.is_none()
            || self
                .confirmed
                .is_some_and(|old| old.epoch != cursor.epoch || old.seq >= cursor.seq)
        {
            return false;
        }
        self.confirmed = Some(cursor);
        true
    }

    pub fn cancel(&mut self) {
        orbist_trace::event!("remote.path.race_cancelled");
        self.race = Arc::new(());
    }

    pub fn disconnected(&mut self) {
        orbist_trace::skip!(
            "Link::disconnected is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
        );
        self.cancel();
        self.active = None;
    }

    pub fn begin_replay(&mut self) {
        orbist_trace::skip!(
            "Link::begin_replay is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
        );
        self.cancel();
        self.confirmed = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressClass {
    Lan,
    Tailnet,
    Loopback,
    Public,
}

#[must_use]
pub fn classify_direct_address(addr: SocketAddr) -> AddressClass {
    orbist_trace::skip!(
        "classify_direct_address is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    match addr.ip() {
        IpAddr::V4(ip) if matches!(ip.octets(), [100, 64..=127, _, _]) => AddressClass::Tailnet,
        IpAddr::V4(ip) if ip.is_private() => AddressClass::Lan,
        IpAddr::V4(ip) if ip.is_loopback() => AddressClass::Loopback,
        IpAddr::V6(ip) if ip.is_unique_local() => AddressClass::Lan,
        IpAddr::V6(ip) if ip.is_loopback() => AddressClass::Loopback,
        IpAddr::V4(_) | IpAddr::V6(_) => AddressClass::Public,
    }
}

#[must_use]
pub fn order_direct_addresses(addresses: &[SocketAddr]) -> Vec<SocketAddr> {
    orbist_trace::skip!(
        "order_direct_addresses is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    let mut seen = HashSet::new();
    let mut indexed: Vec<(AddressClass, usize, SocketAddr)> = Vec::new();
    for (index, &addr) in addresses.iter().enumerate() {
        if addr.port() != 0 && seen.insert(addr) {
            indexed.push((classify_direct_address(addr), index, addr));
        }
    }
    indexed.sort_by_key(|(class, index, _)| (*class, *index));
    indexed.into_iter().map(|(_, _, addr)| addr).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteClass {
    DirectLan,
    Tailscale,
    Ssh,
    PrimaryRelay,
    SecondaryRelay,
    FallbackRelay,
}

impl RouteClass {
    #[must_use]
    pub const fn is_relayed(self) -> bool {
        orbist_trace::skip!(
            "RouteClass::is_relayed is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        matches!(
            self,
            Self::PrimaryRelay | Self::SecondaryRelay | Self::FallbackRelay
        )
    }

    #[must_use]
    pub const fn is_direct(self) -> bool {
        orbist_trace::skip!(
            "RouteClass::is_direct is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        matches!(self, Self::DirectLan | Self::Tailscale)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteDescriptor {
    pub class: RouteClass,
    pub endpoint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
    Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthState {
    Unverified,
    Authenticated,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHealth {
    pub connection: ConnectionState,
    pub authentication: AuthState,
    pub config_ready: bool,
    pub active_route: Option<RouteDescriptor>,
    pub last_contact_ms: Option<u64>,
    pub stale: bool,
    pub failure_reason: Option<String>,
    pub confirmed_cursor: Option<(u64, u64)>,
}

impl SessionHealth {
    #[must_use]
    pub fn disconnected(config_ready: bool, failure_reason: Option<String>) -> Self {
        orbist_trace::skip!(
            "SessionHealth::disconnected is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
        );
        Self {
            connection: ConnectionState::Disconnected,
            authentication: AuthState::Unverified,
            config_ready,
            active_route: None,
            last_contact_ms: None,
            stale: true,
            failure_reason,
            confirmed_cursor: None,
        }
    }

    #[must_use]
    pub fn is_stale_at(&self, now_ms: u64, freshness_window_ms: u64) -> bool {
        orbist_trace::skip!(
            "SessionHealth::is_stale_at is a read-only or arithmetic helper for the path scheduling; its caller records any transition"
        );
        match self.last_contact_ms {
            Some(last) => now_ms.saturating_sub(last) > freshness_window_ms,
            None => true,
        }
    }

    pub fn refresh_staleness(&mut self, now_ms: u64, freshness_window_ms: u64) {
        orbist_trace::skip!(
            "SessionHealth::refresh_staleness is an internal helper of the path scheduling with no externally visible transition of its own"
        );
        self.stale = self.is_stale_at(now_ms, freshness_window_ms);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DialRank {
    Direct,
    Relayed,
}

pub const DIAL_SLOTS: usize = 4;
pub const MAX_DIAL_SLOTS: usize = 32;
pub const DIAL_HOLD: Duration = Duration::from_secs(5);

#[must_use]
pub fn slots_for_mesh_size(peers: usize) -> usize {
    orbist_trace::skip!(
        "slots_for_mesh_size is a deterministic or low-level step of the path scheduling and its owning caller records the resulting state change"
    );
    if peers <= 32 {
        DIAL_SLOTS
    } else {
        peers.div_ceil(16).clamp(DIAL_SLOTS, MAX_DIAL_SLOTS)
    }
}
