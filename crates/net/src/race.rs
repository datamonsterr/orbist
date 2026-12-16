use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use orbist_protocol::PeerIdentity;
use orbist_remote::paths::{
    AddressClass, DEFAULT_DIRECT_HEAD_START_MS, DEFAULT_FALLBACK_HEAD_START_MS,
    DEFAULT_PRIMARY_HEAD_START_MS, DIAL_HOLD, DIAL_SLOTS, DialRank, MAX_DIAL_SLOTS, OPEN_TIMEOUT,
    RouteClass, RouteDescriptor, UPGRADE_TIMEOUT, classify_direct_address, compute_schedule,
    order_direct_addresses, slots_for_mesh_size,
};
use tokio::{
    sync::oneshot,
    task::{JoinHandle, JoinSet},
    time::{sleep, timeout},
};

use crate::{
    Direct, FramedConnection, KeyedTransport, NetError, RelayEndpoint, RelayRoute, Route,
    SshTunnel, Stream,
};

#[derive(Clone)]
pub struct DialGate {
    state: Arc<Mutex<GateState>>,
    hold: Duration,
}

struct GateState {
    capacity: usize,
    waiters: VecDeque<(DialRank, u64, oneshot::Sender<DialSlot>)>,
    next_waiter: u64,
    in_flight: usize,
    live: usize,
    max_in_flight: usize,
    order: u64,
}

struct ReservedSlot {
    freed: Arc<AtomicBool>,
    granted: u64,
    released: Arc<AtomicU64>,
}

impl Default for DialGate {
    fn default() -> Self {
        orbist_trace::skip!(
            "<DialGate as Default>::default only constructs a route racing helper value with no transition to record"
        );
        Self::new(DIAL_SLOTS, DIAL_HOLD)
    }
}

impl DialGate {
    #[must_use]
    pub fn for_mesh_size(peers: usize) -> Self {
        orbist_trace::skip!(
            "DialGate::for_mesh_size is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        Self::new(slots_for_mesh_size(peers), DIAL_HOLD)
    }

    #[must_use]
    pub fn new(slots: usize, hold: Duration) -> Self {
        orbist_trace::skip!(
            "DialGate::new only constructs a route racing helper value with no transition to record"
        );
        Self {
            state: Arc::new(Mutex::new(GateState {
                capacity: slots.clamp(1, MAX_DIAL_SLOTS),
                waiters: VecDeque::new(),
                next_waiter: 0,
                in_flight: 0,
                live: 0,
                max_in_flight: 0,
                order: 0,
            })),
            hold,
        }
    }

    pub fn resize(&self, target_slots: usize) {
        let target = target_slots.clamp(1, MAX_DIAL_SLOTS);
        orbist_trace::event!("net.dial_gate.resized", "slots": target);
        let should_drain = {
            let mut s = self.lock();
            s.capacity = target;
            s.in_flight < s.capacity && !s.waiters.is_empty()
        };
        if should_drain {
            self.drain_waiters();
        }
    }

    #[must_use]
    pub fn capacity(&self) -> usize {
        orbist_trace::skip!(
            "DialGate::capacity is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        self.lock().capacity
    }

    fn lock(&self) -> MutexGuard<'_, GateState> {
        orbist_trace::skip!(
            "DialGate::lock is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn admit(&self, rank: DialRank) -> DialSlot {
        orbist_trace::skip!(
            "DialGate::admit is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        loop {
            let Some(slot) = self.wait_for_slot(rank).await else {
                continue;
            };
            if !slot.freed.load(Ordering::Acquire) {
                return slot;
            }
        }
    }

    async fn wait_for_slot(&self, rank: DialRank) -> Option<DialSlot> {
        orbist_trace::skip!(
            "DialGate::wait_for_slot is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        let (id, rx, should_drain) = {
            let mut s = self.lock();
            if s.in_flight < s.capacity
                && s.live < s.capacity.saturating_mul(2)
                && s.waiters.is_empty()
            {
                let reserved = Self::reserve_locked(&mut s);
                drop(s);
                return Some(self.activate(reserved));
            }
            let (tx, rx) = oneshot::channel();
            let id = s.next_waiter;
            s.next_waiter += 1;
            let at = s
                .waiters
                .iter()
                .position(|(r, _, _)| *r > rank)
                .unwrap_or(s.waiters.len());
            s.waiters.insert(at, (rank, id, tx));
            (id, rx, s.in_flight < s.capacity)
        };
        let queued = Queued { gate: self, id };
        if should_drain {
            self.drain_waiters();
        }
        let slot = rx.await.ok()?;
        std::mem::forget(queued);
        Some(slot)
    }

    #[must_use]
    pub fn max_in_flight(&self) -> usize {
        orbist_trace::skip!(
            "DialGate::max_in_flight is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        self.lock().max_in_flight
    }

    #[must_use]
    pub fn in_flight(&self) -> usize {
        orbist_trace::skip!(
            "DialGate::in_flight is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        self.lock().in_flight
    }

    #[must_use]
    pub fn tick(&self) -> u64 {
        orbist_trace::skip!(
            "DialGate::tick is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        let mut s = self.lock();
        s.order += 1;
        s.order
    }

    fn reserve_locked(s: &mut GateState) -> ReservedSlot {
        orbist_trace::skip!(
            "DialGate::reserve_locked is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        s.in_flight += 1;
        s.live += 1;
        s.max_in_flight = s.max_in_flight.max(s.in_flight);
        s.order += 1;
        ReservedSlot {
            freed: Arc::new(AtomicBool::new(false)),
            granted: s.order,
            released: Arc::new(AtomicU64::new(0)),
        }
    }

    fn activate(&self, reserved: ReservedSlot) -> DialSlot {
        orbist_trace::skip!(
            "DialGate::activate is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        let gate = self.clone();
        let freed = Arc::clone(&reserved.freed);
        let released = Arc::clone(&reserved.released);
        let hold = self.hold;
        let timer = tokio::spawn(async move {
            sleep(hold).await;
            gate.release(&freed, &released);
        });
        DialSlot {
            gate: self.clone(),
            freed: reserved.freed,
            granted: reserved.granted,
            released: reserved.released,
            timer,
        }
    }

    fn release(&self, freed: &AtomicBool, released: &AtomicU64) {
        orbist_trace::skip!(
            "DialGate::release is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        if freed.swap(true, Ordering::AcqRel) {
            return;
        }
        let should_drain = {
            let mut s = self.lock();
            s.in_flight = s.in_flight.saturating_sub(1);
            s.order += 1;
            released.store(s.order, Ordering::Release);
            !s.waiters.is_empty()
        };
        if should_drain {
            self.drain_waiters();
        }
    }

    fn finish_live(&self) {
        orbist_trace::skip!(
            "DialGate::finish_live is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        let should_drain = {
            let mut s = self.lock();
            s.live = s.live.saturating_sub(1);
            s.in_flight < s.capacity && !s.waiters.is_empty()
        };
        if should_drain {
            self.drain_waiters();
        }
    }

    fn drain_waiters(&self) {
        orbist_trace::skip!(
            "DialGate::drain_waiters is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        loop {
            let next = {
                let mut s = self.lock();
                if s.in_flight >= s.capacity || s.live >= s.capacity.saturating_mul(2) {
                    return;
                }
                let Some((_, _, tx)) = s.waiters.pop_front() else {
                    return;
                };
                let reserved = Self::reserve_locked(&mut s);
                (tx, reserved)
            };
            let (tx, reserved) = next;
            let slot = self.activate(reserved);
            if let Err(slot) = tx.send(slot) {
                drop(slot);
            }
        }
    }
}

struct Queued<'a> {
    gate: &'a DialGate,
    id: u64,
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        orbist_trace::skip!(
            "<Queued < '_ > as Drop>::drop is a drop guard whose release is already covered by the traced owner that created it"
        );
        let mut s = self.gate.lock();
        if let Some(pos) = s.waiters.iter().position(|(_, id, _)| *id == self.id) {
            s.waiters.remove(pos);
        }
    }
}

pub struct DialSlot {
    gate: DialGate,
    freed: Arc<AtomicBool>,
    granted: u64,
    released: Arc<AtomicU64>,
    timer: JoinHandle<()>,
}

impl DialSlot {
    #[must_use]
    pub const fn granted(&self) -> u64 {
        orbist_trace::skip!(
            "DialSlot::granted is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        self.granted
    }

    #[must_use]
    pub fn released(&self) -> Arc<AtomicU64> {
        orbist_trace::skip!(
            "DialSlot::released is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        Arc::clone(&self.released)
    }
}

impl Drop for DialSlot {
    fn drop(&mut self) {
        orbist_trace::skip!(
            "<DialSlot as Drop>::drop is a drop guard whose release is already covered by the traced owner that created it"
        );
        self.timer.abort();
        self.gate.release(&self.freed, &self.released);
        self.gate.finish_live();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveRoute {
    pub class: RouteClass,
    pub endpoint: String,
    pub address: SocketAddr,
}

impl ActiveRoute {
    #[must_use]
    pub const fn is_relayed(&self) -> bool {
        orbist_trace::skip!(
            "ActiveRoute::is_relayed is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        self.class.is_relayed()
    }

    #[must_use]
    pub const fn is_direct(&self) -> bool {
        orbist_trace::skip!(
            "ActiveRoute::is_direct is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        self.class.is_direct()
    }

    #[must_use]
    pub fn descriptor(&self) -> RouteDescriptor {
        orbist_trace::skip!(
            "ActiveRoute::descriptor is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        RouteDescriptor {
            class: self.class,
            endpoint: self.endpoint.clone(),
        }
    }
}

pub struct LiveConnection {
    pub connection: FramedConnection<Stream>,
    pub route: ActiveRoute,
}

#[derive(Clone)]
pub struct RouteTarget {
    pub direct_addresses: Vec<SocketAddr>,
    pub ssh: Option<(SocketAddr, Arc<SshTunnel>)>,
    pub relays: Vec<RelayEndpoint>,
    pub relay_enabled: bool,
}

impl RouteTarget {
    #[must_use]
    pub fn new(direct_addresses: Vec<SocketAddr>) -> Self {
        orbist_trace::skip!(
            "RouteTarget::new only constructs a route racing helper value with no transition to record"
        );
        Self {
            direct_addresses,
            ssh: None,
            relays: Vec::new(),
            relay_enabled: true,
        }
    }

    #[must_use]
    pub fn with_ssh(mut self, target: SocketAddr, tunnel: Arc<SshTunnel>) -> Self {
        orbist_trace::skip!(
            "RouteTarget::with_ssh only constructs a route racing helper value with no transition to record"
        );
        self.ssh = Some((target, tunnel));
        self
    }

    #[must_use]
    pub fn with_relays(mut self, relays: Vec<RelayEndpoint>, enabled: bool) -> Self {
        orbist_trace::skip!(
            "RouteTarget::with_relays only constructs a route racing helper value with no transition to record"
        );
        self.relays = relays;
        self.relay_enabled = enabled;
        self
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RaceConfig {
    pub direct_head_start: Duration,
    pub primary_head_start: Duration,
    pub fallback_head_start: Duration,
    pub open_timeout: Duration,
    pub upgrade_timeout: Duration,
}

impl Default for RaceConfig {
    fn default() -> Self {
        orbist_trace::skip!(
            "<RaceConfig as Default>::default only constructs a route racing helper value with no transition to record"
        );
        Self {
            direct_head_start: Duration::from_millis(DEFAULT_DIRECT_HEAD_START_MS),
            primary_head_start: Duration::from_millis(DEFAULT_PRIMARY_HEAD_START_MS),
            fallback_head_start: Duration::from_millis(DEFAULT_FALLBACK_HEAD_START_MS),
            open_timeout: OPEN_TIMEOUT,
            upgrade_timeout: UPGRADE_TIMEOUT,
        }
    }
}

enum PlannedCandidate {
    Direct {
        class: RouteClass,
        address: SocketAddr,
        start: Duration,
    },
    Ssh {
        target: SocketAddr,
        tunnel: Arc<SshTunnel>,
        start: Duration,
    },
    Relay {
        class: RouteClass,
        endpoint: RelayEndpoint,
        start: Duration,
    },
}

impl PlannedCandidate {
    fn rank(&self) -> DialRank {
        orbist_trace::skip!(
            "PlannedCandidate::rank is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        match self {
            Self::Direct { .. } | Self::Ssh { .. } => DialRank::Direct,
            Self::Relay { .. } => DialRank::Relayed,
        }
    }

    fn start(&self) -> Duration {
        orbist_trace::skip!(
            "PlannedCandidate::start is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        match self {
            Self::Direct { start, .. } | Self::Ssh { start, .. } | Self::Relay { start, .. } => {
                *start
            }
        }
    }
}

pub struct RouteRacer {
    config: RaceConfig,
    gate: DialGate,
    relay_won_last: AtomicBool,
}

impl Default for RouteRacer {
    fn default() -> Self {
        orbist_trace::skip!(
            "<RouteRacer as Default>::default only constructs a route racing helper value with no transition to record"
        );
        Self::new(RaceConfig::default(), DialGate::default())
    }
}

impl RouteRacer {
    #[must_use]
    pub fn new(config: RaceConfig, gate: DialGate) -> Self {
        orbist_trace::skip!(
            "RouteRacer::new only constructs a route racing helper value with no transition to record"
        );
        Self {
            config,
            gate,
            relay_won_last: AtomicBool::new(false),
        }
    }

    #[must_use]
    pub fn relay_won_last(&self) -> bool {
        orbist_trace::skip!(
            "RouteRacer::relay_won_last is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        self.relay_won_last.load(Ordering::Acquire)
    }

    pub fn reset_preference(&self) {
        orbist_trace::event!("net.route.preference_reset");
        self.relay_won_last.store(false, Ordering::Release);
    }

    #[must_use]
    pub fn gate(&self) -> &DialGate {
        orbist_trace::skip!(
            "RouteRacer::gate is a read-only or arithmetic helper for the route racing helper; its caller records any transition"
        );
        &self.gate
    }

    pub async fn connect<R: Route + 'static>(
        &self,
        transport: &Arc<KeyedTransport<R>>,
        pinned: &PeerIdentity,
        target: &RouteTarget,
    ) -> Result<LiveConnection, NetError> {
        let candidates = self.plan_connect(target);
        orbist_trace::event!("net.route.race_started", "candidates": candidates.len());
        if candidates.is_empty() {
            if !target.relay_enabled && !target.relays.is_empty() {
                return Err(NetError::RelayDisabled);
            }
            return Err(NetError::Unreachable(SocketAddr::from(([0, 0, 0, 0], 0))));
        }
        let result = self
            .race_candidates(transport, pinned, candidates, self.config.open_timeout)
            .await;
        match result {
            Ok(live) => {
                self.relay_won_last
                    .store(live.route.is_relayed(), Ordering::Release);
                Ok(live)
            }
            Err(error) => {
                if !target.relay_enabled
                    && !target.relays.is_empty()
                    && !matches!(
                        error,
                        NetError::IdentityMismatch { .. }
                            | NetError::ForeignTailnet { .. }
                            | NetError::UnknownPeer(_)
                    )
                {
                    Err(NetError::RelayDisabled)
                } else {
                    Err(error)
                }
            }
        }
    }

    pub async fn probe_upgrade<R: Route + 'static>(
        &self,
        transport: &Arc<KeyedTransport<R>>,
        pinned: &PeerIdentity,
        current: &ActiveRoute,
        target: &RouteTarget,
    ) -> Option<LiveConnection> {
        orbist_trace::event!("net.route.upgrade_probe", "current_direct": current.is_direct(), "relay_enabled": target.relay_enabled);
        if current.is_direct() {
            return None;
        }
        let direct = self.plan_direct_and_ssh(target);
        if !direct.is_empty()
            && let Ok(live) = self
                .race_candidates(transport, pinned, direct, self.config.upgrade_timeout)
                .await
        {
            self.relay_won_last
                .store(live.route.is_relayed(), Ordering::Release);
            return Some(live);
        }
        if target.relay_enabled && current.class != RouteClass::PrimaryRelay {
            let primary: Vec<PlannedCandidate> = target
                .relays
                .iter()
                .filter(|r| r.enabled && r.primary && r.address.to_string() != current.endpoint)
                .cloned()
                .map(|endpoint| PlannedCandidate::Relay {
                    class: RouteClass::PrimaryRelay,
                    endpoint,
                    start: Duration::ZERO,
                })
                .collect();
            if !primary.is_empty()
                && let Ok(live) = self
                    .race_candidates(transport, pinned, primary, self.config.upgrade_timeout)
                    .await
            {
                self.relay_won_last.store(true, Ordering::Release);
                return Some(live);
            }
        }
        None
    }

    fn plan_direct_and_ssh(&self, target: &RouteTarget) -> Vec<PlannedCandidate> {
        orbist_trace::skip!(
            "RouteRacer::plan_direct_and_ssh is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        let mut out = Vec::new();
        let ordered = order_direct_addresses(&target.direct_addresses);
        let has_direct = !ordered.is_empty();
        for address in ordered {
            let class = match classify_direct_address(address) {
                AddressClass::Tailnet => RouteClass::Tailscale,
                AddressClass::Lan | AddressClass::Loopback | AddressClass::Public => {
                    RouteClass::DirectLan
                }
            };
            out.push(PlannedCandidate::Direct {
                class,
                address,
                start: Duration::ZERO,
            });
        }
        if let Some((ssh_target, tunnel)) = &target.ssh {
            out.push(PlannedCandidate::Ssh {
                target: *ssh_target,
                tunnel: Arc::clone(tunnel),
                start: if has_direct {
                    self.config.direct_head_start
                } else {
                    Duration::ZERO
                },
            });
        }
        out
    }

    fn plan_connect(&self, target: &RouteTarget) -> Vec<PlannedCandidate> {
        orbist_trace::skip!(
            "RouteRacer::plan_connect is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        let mut out = self.plan_direct_and_ssh(target);
        if !target.relay_enabled {
            return out;
        }
        let has_direct = !out.is_empty();
        let primary_relays: Vec<&RelayEndpoint> = target
            .relays
            .iter()
            .filter(|r| r.enabled && r.primary)
            .collect();
        let fallback_relays: Vec<&RelayEndpoint> = target
            .relays
            .iter()
            .filter(|r| r.enabled && !r.primary)
            .collect();
        let schedule = compute_schedule(
            self.relay_won_last(),
            has_direct,
            primary_relays.len(),
            !fallback_relays.is_empty(),
        );
        let head = if has_direct && !self.relay_won_last() {
            self.config.direct_head_start
        } else {
            Duration::ZERO
        };
        let primary_start = if schedule.primary_relay_start_ms > 0 {
            head
        } else {
            Duration::ZERO
        };
        let secondary_start = if primary_relays.len() > 1 {
            head + self.config.primary_head_start
        } else {
            primary_start
        };
        let fallback_start = if primary_relays.is_empty() {
            primary_start
        } else {
            head + self.config.fallback_head_start
        };
        for (index, relay) in primary_relays.into_iter().enumerate() {
            let (class, start) = if index == 0 {
                (RouteClass::PrimaryRelay, primary_start)
            } else {
                (RouteClass::SecondaryRelay, secondary_start)
            };
            out.push(PlannedCandidate::Relay {
                class,
                endpoint: relay.clone(),
                start,
            });
        }
        for relay in fallback_relays {
            out.push(PlannedCandidate::Relay {
                class: RouteClass::FallbackRelay,
                endpoint: relay.clone(),
                start: fallback_start,
            });
        }
        out
    }

    async fn race_candidates<R: Route + 'static>(
        &self,
        transport: &Arc<KeyedTransport<R>>,
        pinned: &PeerIdentity,
        candidates: Vec<PlannedCandidate>,
        deadline: Duration,
    ) -> Result<LiveConnection, NetError> {
        orbist_trace::skip!(
            "RouteRacer::race_candidates is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
        );
        let mut set: JoinSet<Result<LiveConnection, NetError>> = JoinSet::new();
        for candidate in candidates {
            let transport = Arc::clone(transport);
            let pinned = pinned.clone();
            let gate = self.gate.clone();
            set.spawn(async move {
                let start = candidate.start();
                if !start.is_zero() {
                    sleep(start).await;
                }
                let _slot = gate.admit(candidate.rank()).await;
                open_and_authenticate(&transport, &pinned, candidate).await
            });
        }
        let mut last_error = NetError::TimedOut;
        let outcome = timeout(deadline, async {
            while let Some(joined) = set.join_next().await {
                match joined {
                    Ok(Ok(live)) => {
                        set.abort_all();
                        return Ok(live);
                    }
                    Ok(Err(error)) => {
                        last_error = prefer_error(last_error, error);
                    }
                    Err(_) => {}
                }
            }
            Err(last_error)
        })
        .await;
        set.abort_all();
        match outcome {
            Ok(result) => result,
            Err(_) => Err(NetError::TimedOut),
        }
    }
}

fn error_priority(error: &NetError) -> u8 {
    orbist_trace::skip!(
        "error_priority is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
    );
    match error {
        NetError::IdentityMismatch { .. } | NetError::ForeignTailnet { .. } => 4,
        NetError::UnknownPeer(_) => 3,
        NetError::Relay(_) | NetError::Ssh(_) | NetError::RelayDisabled => 2,
        NetError::Unreachable(_) | NetError::Closed | NetError::Io(_) => 1,
        _ => 0,
    }
}

fn prefer_error(current: NetError, candidate: NetError) -> NetError {
    orbist_trace::skip!(
        "prefer_error is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
    );
    if error_priority(&candidate) >= error_priority(&current) {
        candidate
    } else {
        current
    }
}

async fn open_and_authenticate<R: Route>(
    transport: &KeyedTransport<R>,
    pinned: &PeerIdentity,
    candidate: PlannedCandidate,
) -> Result<LiveConnection, NetError> {
    orbist_trace::skip!(
        "open_and_authenticate is a deterministic or low-level step of the route racing helper and its owning caller records the resulting state change"
    );
    match candidate {
        PlannedCandidate::Direct { class, address, .. } => {
            let stream = Direct.open(address).await?;
            let connection = transport.connect_stream(stream, address, pinned).await?;
            Ok(LiveConnection {
                connection,
                route: ActiveRoute {
                    class,
                    endpoint: address.to_string(),
                    address,
                },
            })
        }
        PlannedCandidate::Ssh { target, tunnel, .. } => {
            let stream = tunnel.open(target).await?;
            let connection = transport.connect_stream(stream, target, pinned).await?;
            Ok(LiveConnection {
                connection,
                route: ActiveRoute {
                    class: RouteClass::Ssh,
                    endpoint: format!("ssh://{target}"),
                    address: target,
                },
            })
        }
        PlannedCandidate::Relay {
            class, endpoint, ..
        } => {
            let address = endpoint.address;
            let route = RelayRoute::new(endpoint, pinned.node_key.0.clone());
            let stream = route.open_stream().await?;
            let connection = transport.connect_stream(stream, address, pinned).await?;
            Ok(LiveConnection {
                connection,
                route: ActiveRoute {
                    class,
                    endpoint: address.to_string(),
                    address,
                },
            })
        }
    }
}
