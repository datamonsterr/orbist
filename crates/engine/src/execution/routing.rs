use std::collections::{BTreeMap, BTreeSet};

use orbist_domain::tasks::{AttemptId, AttemptRef, TaskId};
use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{NodeKey, PeerIdentity, Refusal};
use orbist_routing::{
    Connection, HoldReason, Priority, Resources, Slots, Task, WorkKind, Worker,
    availability::{
        AvailabilityPolicy, HostAvailability, ObservedWorker, PlacementHold, PlacementMode, busy,
        check_observed_worker,
    },
    budget::Budget,
    forecast::{Quota, Subscription, estimate, plan},
    presets::{Dimension, Limits, Preset, Reading, admission},
    rank,
    reuse::{Offer, Session, leaders},
};
use orbist_store::Change;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::binding::unreconciled;
use super::{
    gate::{policy_revision, queued_key, turn_key},
    judgment::{Judge, judge},
    lease::lease,
    models::{Model, SlotError, launch_model},
    placement::{Machine, Need, Unplaced, place},
    quota::{Allowance, allowance, costs},
    scope::{account_models, in_scope},
    settings::compatibility,
};
use crate::journal;

mod nodes;
mod observations;
pub use nodes::review_nodes;
use observations::observation_key;
pub use observations::{
    WorkerObservation, WorkerPressure, observe_worker, report_telemetry, report_worker,
};

pub fn set_explicit_only(
    journal: &mut impl Durable,
    machine: &str,
    enabled: bool,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("routing.explicit_only_set", "machine": machine, "enabled": enabled);
    store(journal, format!("explicit-only/{machine}"), &enabled)
}

pub fn set_long_job(
    journal: &mut impl Durable,
    task: &str,
    enabled: bool,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("routing.long_job_set", "task": task, "enabled": enabled);
    store(journal, format!("long-job/{task}"), &enabled)
}

const PERMISSIONS: &[&str] = &[];
const CONFIG: &str = "";
const POLICY: &str = "launch";
const SAMPLES: usize = 3;
pub const TELEMETRY_PROTOCOL: u32 = 1;
pub const TELEMETRY_FRESH_SECS: u64 = 60;
const BORROWING: u64 = 1 << 32;
pub const AGED_AFTER_SECS: u64 = 300;
const BACKLOG: &str = "backlog";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Gauge {
    Cpu,
    Ram,
    Disk,
    Network,
    Gpu,
}

impl Gauge {
    pub const ALL: [Self; 5] = [Self::Cpu, Self::Ram, Self::Disk, Self::Network, Self::Gpu];

    #[must_use]
    pub fn of(self, resources: &Resources) -> u64 {
        match self {
            Self::Cpu => resources.cpu_millicores,
            Self::Ram => resources.ram_mib,
            Self::Disk => resources.disk_mib,
            Self::Network => resources.network_kbps,
            Self::Gpu => resources.gpu_milli_devices,
        }
    }

    pub fn set(self, resources: &mut Resources, amount: u64) {
        *match self {
            Self::Cpu => &mut resources.cpu_millicores,
            Self::Ram => &mut resources.ram_mib,
            Self::Disk => &mut resources.disk_mib,
            Self::Network => &mut resources.network_kbps,
            Self::Gpu => &mut resources.gpu_milli_devices,
        } = amount;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capacity {
    pub preset: Preset,
    pub agents: u32,
    pub builds: u32,
    pub reserve: u32,
    pub caps: BTreeMap<Gauge, u64>,
    pub min_battery_percent: u8,
    pub max_celsius: u8,
    pub hours: Option<(u8, u8)>,
}

impl Capacity {
    pub(crate) fn agent_slots(&self, active: u32) -> Slots {
        orbist_trace::skip!("Read preset and configured concurrency before dispatch");
        let default = match self.preset {
            Preset::Dedicated => 4,
            Preset::Balanced => 3,
            Preset::Background => 2,
            Preset::Paused => 0,
        };
        Slots {
            active,
            capacity: if self.preset == Preset::Paused {
                0
            } else if self.agents == u32::MAX {
                default
            } else {
                self.agents
            },
            interactive_reserve: self.reserve,
        }
    }
}

impl Default for Capacity {
    fn default() -> Self {
        Self {
            preset: Preset::Dedicated,
            agents: u32::MAX,
            builds: u32::MAX,
            reserve: 0,
            caps: BTreeMap::new(),
            min_battery_percent: 0,
            max_celsius: u8::MAX,
            hours: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub machine: String,
    pub account: String,
    pub model: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Withdrawal {
    Disabled,
    Removed,
}

impl Withdrawal {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Removed => "removed",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Telemetry {
    pub used: Resources,
    pub battery_percent: Option<u8>,
    pub on_battery: bool,
    pub celsius: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryReport {
    pub protocol: u32,
    pub observed_at: u64,
    pub telemetry: Telemetry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Doubt {
    Foreign,
    Revoked,
    Unpinned,
    Stale,
    Incompatible,
}

impl Doubt {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::Foreign => "foreign tailnet",
            Self::Revoked => "revoked",
            Self::Unpinned => "wrong pin",
            Self::Stale => "stale",
            Self::Incompatible => "incompatible",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Demand {
    pub kind: WorkKind,
    pub priority: Priority,
    pub resources: Resources,
    pub tokens: u64,
    pub urgency: Urgency,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Terms {
    pub budget: Option<u64>,
    pub resets_in: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Context {
    pub authorized: bool,
    pub local_files: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Routed {
    pub machine: String,
    pub borrowed: Vec<String>,
    pub account: Option<String>,
    pub model: Option<Model>,
    pub reuse_session: bool,
    pub kind: WorkKind,
    pub resources: Resources,
    pub urgency: Urgency,
    pub background: bool,
    pub released: bool,
}

#[derive(Debug, Clone)]
pub struct Station<'a> {
    pub machine: Machine<'a>,
    pub peer: &'a PeerIdentity,
    pub online: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Launch<'a> {
    pub task: &'a str,
    pub needs: &'a [Need],
    pub portable: &'a BTreeSet<String>,
    pub pinned: Option<&'a str>,
    pub now: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum Blocked {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("already running")]
    Running,
    #[error(transparent)]
    Unplaced(#[from] Unplaced),
    #[error("{}", held(*.0))]
    Held(HoldReason),
    #[error("{}", .0.reason())]
    Distrusted(Doubt),
    #[error("waiting for higher priority")]
    Yielding,
    #[error("{}", .0.reason())]
    Withdrawn(Withdrawal),
    #[error("explicit only, pin this machine to use it")]
    ExplicitOnly,
    #[error("machine unavailable")]
    MachineGone,
    #[error("model unavailable")]
    ModelGone,
    #[error("login held elsewhere")]
    LeaseElsewhere,
    #[error("account not allowed for this project")]
    OutOfScope,
    #[error("capacity exhausted")]
    Exhausted,
    #[error("over budget")]
    OverBudget,
    #[error("quota shortfall")]
    Shortage,
    #[error(transparent)]
    Model(#[from] SlotError),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

pub(crate) fn held(reason: HoldReason) -> &'static str {
    match reason {
        HoldReason::NoWorkers => "no machine",
        HoldReason::UnknownPin => "unknown pin",
        HoldReason::Untrusted => "untrusted",
        HoldReason::PermissionDenied => "permission denied",
        HoldReason::IncompatibleConfig => "incompatible",
        HoldReason::Offline => "offline",
        HoldReason::TailscaleDisconnected => "tailscale disconnected",
        HoldReason::Paused => "paused",
        HoldReason::BackgroundNotOptedIn => "backlog not enabled",
        HoldReason::Battery => "battery",
        HoldReason::Thermal => "thermal",
        HoldReason::OutsideSchedule => "outside schedule",
        HoldReason::CpuLimit => "cpu limit",
        HoldReason::RamLimit => "ram limit",
        HoldReason::DiskLimit => "disk limit",
        HoldReason::NetworkLimit => "network limit",
        HoldReason::GpuLimit => "gpu limit",
        HoldReason::AtCapacity => "at capacity",
        HoldReason::InteractiveReserve => "interactive reserve",
    }
}

fn stored<V: DeserializeOwned + Default>(
    journal: &impl Durable,
    key: &str,
) -> Result<V, ReplicaError> {
    Ok(journal::read(journal, key)?.unwrap_or_default())
}

fn store<V: Serialize>(
    journal: &mut impl Durable,
    key: String,
    value: &V,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(key, value)?])
}

pub(crate) fn capacity_key(machine: &str) -> String {
    orbist_trace::skip!("Pure lookup key for stored machine capacity");
    format!("capacity/{machine}")
}

pub(crate) fn telemetry_key(node: &NodeKey) -> String {
    orbist_trace::skip!("Pure lookup key for worker telemetry");
    format!("telemetry/{}", node.0)
}

fn doubt_key(node: &NodeKey) -> String {
    format!("doubt/{}", node.0)
}

fn demand_key(task: &str) -> String {
    format!("demand/{task}")
}

fn terms_key(account: &str) -> String {
    format!("terms/{account}")
}

fn context_key(task: &str, machine: &str) -> String {
    format!("context/{task}/{machine}")
}

fn reservation_key(task: &str) -> String {
    format!("reservation/{task}")
}

pub fn capacity(journal: &impl Durable, machine: &str) -> Result<Capacity, ReplicaError> {
    stored(journal, &capacity_key(machine))
}

pub(crate) fn check_destination(home: &Coordinator, node: &NodeKey) -> Result<(), Blocked> {
    let name = home.member_name(node).ok_or(Refusal::NotEnrolled)?;
    let capacity = journal::get::<Capacity>(home, &capacity_key(name))?;
    if capacity.is_some_and(|known| known.preset == Preset::Paused) {
        return Err(Blocked::Held(HoldReason::Paused));
    }
    Ok(())
}

pub fn set_capacity(
    journal: &mut impl Durable,
    machine: &str,
    capacity: &Capacity,
) -> Result<(), ReplicaError> {
    store(journal, capacity_key(machine), capacity)
}

pub fn telemetry(journal: &impl Durable, node: &NodeKey) -> Result<Telemetry, ReplicaError> {
    stored(journal, &telemetry_key(node))
}

pub(super) fn identified(home: &Coordinator, peer: &PeerIdentity) -> Result<(), Doubt> {
    if peer == home.identity() {
        return Ok(());
    }
    home.confirms(peer).map_err(|refusal| match refusal {
        Refusal::ForeignTailnet => Doubt::Foreign,
        Refusal::Revoked => Doubt::Revoked,
        _ => Doubt::Unpinned,
    })
}

pub fn demand(journal: &impl Durable, task: &str) -> Result<Demand, ReplicaError> {
    stored(journal, &demand_key(task))
}

pub fn set_demand(
    journal: &mut impl Durable,
    task: &str,
    demand: &Demand,
) -> Result<(), ReplicaError> {
    store(journal, demand_key(task), demand)
}

pub fn terms(journal: &impl Durable, account: &str) -> Result<Terms, ReplicaError> {
    stored(journal, &terms_key(account))
}

pub fn set_terms(
    journal: &mut impl Durable,
    account: &str,
    terms: Terms,
) -> Result<(), ReplicaError> {
    store(journal, terms_key(account), &terms)
}

pub fn context(journal: &impl Durable, task: &str, machine: &str) -> Result<Context, ReplicaError> {
    stored(journal, &context_key(task, machine))
}

pub fn set_context(
    journal: &mut impl Durable,
    task: &str,
    machine: &str,
    context: Context,
) -> Result<(), ReplicaError> {
    store(journal, context_key(task, machine), &context)
}

fn since_key(task: &str) -> String {
    format!("since/{task}")
}

fn selection_key(task: &str) -> String {
    format!("selection/{task}")
}

fn withdrawal_key(account: &str) -> String {
    format!("withdrawn/{account}")
}

pub fn selection(journal: &impl Durable, task: &str) -> Result<Option<Selection>, ReplicaError> {
    journal::read(journal, &selection_key(task))
}

pub fn set_selection(
    journal: &mut impl Durable,
    task: &str,
    selection: &Selection,
) -> Result<(), ReplicaError> {
    store(journal, selection_key(task), selection)
}

pub fn withdraw_account(
    journal: &mut impl Durable,
    account: &str,
    withdrawal: Withdrawal,
) -> Result<(), ReplicaError> {
    store(journal, withdrawal_key(account), &withdrawal)
}

pub(super) fn withdrawn(
    journal: &impl Durable,
    account: &str,
) -> Result<Option<Withdrawal>, ReplicaError> {
    journal::read(journal, &withdrawal_key(account))
}

fn available(
    journal: &impl Durable,
    selection: &Selection,
    stations: &[Station<'_>],
) -> Result<(), Blocked> {
    if !stations
        .iter()
        .any(|station| station.machine.id == selection.machine)
    {
        return Err(Blocked::MachineGone);
    }
    if let Some(withdrawal) = withdrawn(journal, &selection.account)? {
        return Err(Blocked::Withdrawn(withdrawal));
    }
    if lease(journal, &selection.account)?.is_some_and(|held| held.holder != selection.machine) {
        return Err(Blocked::LeaseElsewhere);
    }
    if account_models(journal, &selection.account)?
        .is_some_and(|listed| !listed.contains(&selection.model))
    {
        return Err(Blocked::ModelGone);
    }
    match launch_model(journal, &selection.account) {
        Ok(model) if model.name == selection.model => Ok(()),
        Ok(_) | Err(SlotError::Unselected | SlotError::Vanished(_)) => Err(Blocked::ModelGone),
        Err(error) => Err(error.into()),
    }
}

pub fn backlog(journal: &impl Durable) -> Result<bool, ReplicaError> {
    stored(journal, BACKLOG)
}

pub fn set_backlog(journal: &mut impl Durable, enabled: bool) -> Result<(), ReplicaError> {
    store(journal, BACKLOG.to_owned(), &enabled)
}

fn yields(
    journal: &mut impl Durable,
    launch: &Launch<'_>,
    urgency: Urgency,
) -> Result<bool, ReplicaError> {
    let outranked = urgency == Urgency::Low
        && reservations(journal)?
            .iter()
            .any(|held| held.urgency == Urgency::High);
    if !outranked {
        return Ok(false);
    }
    let key = since_key(launch.task);
    let since = if let Some(since) = journal::read(journal, &key)? {
        since
    } else {
        store(journal, key, &launch.now)?;
        launch.now
    };
    Ok(launch.now.saturating_sub(since) < AGED_AFTER_SECS)
}

pub fn routed(journal: &impl Durable, task: &str) -> Result<Option<Routed>, ReplicaError> {
    journal::read(journal, &reservation_key(task))
}

pub fn reservations(journal: &impl Durable) -> Result<Vec<Routed>, ReplicaError> {
    let mut held: Vec<Routed> = journal::scan(journal, "reservation/")?;
    held.retain(|reservation| !reservation.released);
    Ok(held)
}

fn outlook_key(machine: &str) -> String {
    format!("shortfall/{machine}")
}

pub fn report_shortfall(
    journal: &mut impl Durable,
    machine: &str,
    short: bool,
) -> Result<(), ReplicaError> {
    store(journal, outlook_key(machine), &short)
}

pub fn shortfall(journal: &impl Durable, machine: &str) -> Result<bool, ReplicaError> {
    stored(journal, &outlook_key(machine))
}

pub fn rebalance(
    journal: &mut impl Durable,
    home: &mut Coordinator,
    stations: &[Station<'_>],
    small: &mut dyn Judge,
    now: u64,
) -> Result<Vec<(String, Routed)>, Blocked> {
    let mut healthy = Vec::new();
    for station in stations {
        if !shortfall(journal, station.machine.id)? {
            healthy.push(station.clone());
        }
    }
    let mut moved = Vec::new();
    for (key, held) in journal::entries_in::<Routed>(journal, "reservation/")? {
        let Some(task) = key.strip_prefix("reservation/") else {
            continue;
        };
        if held.released
            || !shortfall(journal, &held.machine)?
            || selection(journal, task)?.is_some()
        {
            continue;
        }
        release(journal, task)?;
        let request = Launch {
            task,
            needs: &[],
            portable: &BTreeSet::new(),
            pinned: None,
            now,
        };
        let attempt = AttemptRef {
            task_id: TaskId(task.to_owned()),
            attempt_id: AttemptId("1".to_owned()),
        };
        let routed = route(journal, home, &request, &healthy, small);
        let target = routed.ok().and_then(|routed| {
            let node = healthy
                .iter()
                .find(|station| station.machine.id == routed.machine)?
                .peer
                .node_key
                .clone();
            Some((node, routed))
        });
        let reassigned = match target {
            Some((node, routed)) => home
                .reassign_unoffered(&node, &attempt, &claim(task, &routed)?)
                .ok()
                .map(|()| routed),
            None => None,
        };
        match reassigned {
            Some(routed) => moved.push((task.to_owned(), routed)),
            None => store(journal, reservation_key(task), &held)?,
        }
    }
    Ok(moved)
}

pub fn claim(task: &str, routed: &Routed) -> Result<Vec<Change>, ReplicaError> {
    orbist_trace::skip!("Reservation changes stamped at dispatch");
    claim_at(task, routed, super::quota::wall_clock() / 1000)
}

pub fn claim_at(task: &str, routed: &Routed, now: u64) -> Result<Vec<Change>, ReplicaError> {
    orbist_trace::skip!("Pure reservation and lease timestamp assembly");
    Ok(vec![
        journal::put(reservation_key(task), routed)?,
        journal::put(format!("reservation-start/{task}"), &now)?,
        journal::delete(queued_key(task)),
        journal::delete(turn_key(task)),
        journal::delete(since_key(task)),
    ])
}

pub fn reclaim_expired(journal: &mut impl Durable, now: u64) -> Result<(), ReplicaError> {
    for (key, mut held) in journal::entries_in::<Routed>(journal, "reservation/")? {
        let Some(task) = key.strip_prefix("reservation/") else {
            continue;
        };
        if held.released || unreconciled(journal, task)? {
            continue;
        }
        let start = format!("reservation-start/{task}");
        let Some(at) = journal::read::<u64>(journal, &start)? else {
            journal.record(&[journal::put(start, &now)?])?;
            continue;
        };
        let policy = super::limits::policy(journal, task)?;
        if now.saturating_sub(at) < policy.wall_clock.unwrap_or(policy.no_progress) {
            continue;
        }
        held.released = true;
        journal.record(&[
            journal::put(key.clone(), &held)?,
            journal::put(
                format!("limit-notice/{task}"),
                &"TimedOut: reservation expired",
            )?,
            super::release_pool(task),
        ])?;
        orbist_trace::event!("reservation.expired","task":task);
    }
    Ok(())
}

pub fn release(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    if unreconciled(journal, task)? {
        return Ok(());
    }
    match routed(journal, task)? {
        Some(held) if !held.released => store(
            journal,
            reservation_key(task),
            &Routed {
                released: true,
                ..held
            },
        ),
        _ => Ok(()),
    }
}

struct Load {
    agents: u32,
    builds: u32,
    resources: Resources,
}

fn load(held: &[Routed], machine: &str) -> Load {
    let mut load = Load {
        agents: 0,
        builds: 0,
        resources: Resources::default(),
    };
    for reservation in held.iter().filter(|held| held.machine == machine) {
        match reservation.kind {
            WorkKind::Agent => load.agents += 1,
            WorkKind::Build => load.builds += 1,
        }
        for gauge in Gauge::ALL {
            let total = gauge
                .of(&load.resources)
                .saturating_add(gauge.of(&reservation.resources));
            gauge.set(&mut load.resources, total);
        }
    }
    load
}

fn worker(
    journal: &impl Durable,
    station: &Station<'_>,
    held: &[Routed],
    hour: u8,
    snapshot: Option<&observations::Snapshot>,
) -> Result<Worker<'static>, ReplicaError> {
    orbist_trace::skip!("Pure worker snapshot assembly for placement");
    let machine = station.machine.id;
    let capacity = capacity(journal, machine)?;
    let telemetry = telemetry(journal, &station.peer.node_key)?;
    let load = load(held, machine);
    let (agents, builds) = snapshot.map_or((load.agents, load.builds), |sample| {
        let p = sample.observation.pressure;
        let active = |running, setup, pending, prior, held: u32| {
            let observed = busy(running, setup, pending);
            observed.max(held.saturating_add(observed.saturating_sub(prior)))
        };
        (
            active(
                p.agents,
                p.setup_agents,
                p.queued_agents,
                sample.agents,
                load.agents,
            ),
            active(
                p.builds,
                p.setup_builds,
                p.queued_builds,
                sample.builds,
                load.builds,
            ),
        )
    });
    let dimension = |gauge: Gauge| Dimension {
        used: gauge.of(&telemetry.used).max(gauge.of(&load.resources)),
        total: u64::MAX,
        cap: capacity.caps.get(&gauge).copied(),
    };
    let reading = Reading {
        preset: capacity.preset,
        cpu: dimension(Gauge::Cpu),
        ram: dimension(Gauge::Ram),
        disk: dimension(Gauge::Disk),
        network: dimension(Gauge::Network),
        gpu: dimension(Gauge::Gpu),
        battery_percent: telemetry.battery_percent,
        celsius: telemetry.celsius,
        hour,
    };
    let limits = Limits {
        min_battery_percent: capacity.min_battery_percent,
        max_celsius: capacity.max_celsius,
        hours: capacity.hours,
    };
    let slots = |active, most| Slots {
        active,
        capacity: most,
        interactive_reserve: capacity.reserve,
    };
    Ok(Worker {
        permissions: PERMISSIONS,
        config: Some(CONFIG),
        trusted: true,
        connection: Connection::Remote {
            online: station.online,
            tailscale_connected: station.online,
        },
        agent_slots: capacity.agent_slots(agents),
        build_slots: slots(builds, capacity.builds),
        admission: admission(&reading, &limits),
        quality: u32::from(!telemetry.on_battery),
    })
}

fn account(
    journal: &impl Durable,
    candidates: &[&str],
    tokens: u64,
    task: &str,
) -> Result<Option<String>, Blocked> {
    if candidates.is_empty() {
        return Ok(None);
    }
    let mut fitting = Vec::new();
    let mut refusal = Blocked::Shortage;
    for &name in candidates {
        if let Some(withdrawal) = withdrawn(journal, name)? {
            refusal = Blocked::Withdrawn(withdrawal);
            continue;
        }
        if !in_scope(journal, name, task)? {
            refusal = Blocked::OutOfScope;
            continue;
        }
        let terms = terms(journal, name)?;
        let spent = costs(journal, name)?;
        let needed = if tokens > 0 {
            tokens
        } else {
            estimate(&spent, SAMPLES, 0)
        };
        if let Some(limit) = terms.budget {
            let budget = Budget {
                limit,
                spent: spent.iter().sum(),
                reset: terms.resets_in,
            };
            if budget.admit(needed).is_err() {
                refusal = Blocked::OverBudget;
                continue;
            }
        }
        let subscription = Subscription {
            account: name,
            quota: match allowance(journal, name)? {
                Allowance::Unknown => Quota::Unknown,
                Allowance::Stale(left) => Quota::Stale(left),
                Allowance::Fresh(left) => Quota::Fresh(left),
            },
            resets_in: terms.resets_in,
        };
        let fits = if needed > 0 {
            plan(needed, &[subscription]).is_ok()
        } else {
            !matches!(subscription.quota, Quota::Fresh(0) | Quota::Stale(0))
        };
        if fits {
            fitting.push(subscription);
        }
    }
    let chosen = fitting.iter().min_by_key(|known| {
        (
            !matches!(known.quota, Quota::Fresh(_)),
            known.resets_in.unwrap_or(u64::MAX),
            known.account,
        )
    });
    chosen.map_or(Err(refusal), |known| Ok(Some(known.account.to_owned())))
}

#[derive(Debug)]
pub struct PlacementReview {
    pub decision: Result<Routed, Blocked>,
    pub node: Option<NodeKey>,
    pub reasons: BTreeMap<String, String>,
}

type Reasons = BTreeMap<String, String>;

fn rejection(hold: PlacementHold) -> Blocked {
    orbist_trace::skip!("Pure mapping from placement hold to refusal");
    match hold {
        PlacementHold::Router(reason) => Blocked::Held(reason),
        PlacementHold::ExplicitOnly => Blocked::ExplicitOnly,
        PlacementHold::MissingObservation | PlacementHold::StaleObservation => {
            Blocked::Distrusted(Doubt::Stale)
        }
        PlacementHold::NotAlwaysOn => Blocked::MachineGone,
    }
}

struct Eligible<'a> {
    workers: BTreeMap<&'a str, Worker<'static>>,
    always_on: BTreeSet<&'a str>,
    placed: BTreeMap<&'a str, (&'a Station<'a>, Vec<String>)>,
}

fn eligible<'a>(
    journal: &impl Durable,
    home: &Coordinator,
    launch: &Launch<'_>,
    stations: &'a [Station<'a>],
    task: &Task<'_>,
    reasons: &mut Reasons,
) -> Result<Eligible<'a>, Blocked> {
    orbist_trace::skip!("Pure eligibility computation; review_placement records the decision");
    let long_job = stored::<bool>(journal, &format!("long-job/{}", launch.task))?;
    let mut hold: Option<PlacementHold> = None;
    let active_reservations = reservations(journal)?;
    let mut unplaced = Unplaced::NoMachine;
    let mut doubted = None;
    let mut found = Eligible {
        workers: BTreeMap::new(),
        always_on: BTreeSet::new(),
        placed: BTreeMap::new(),
    };
    for station in stations {
        let id = station.machine.id;
        if launch.pinned.is_some_and(|pin| pin != id) {
            reasons.insert(id.to_owned(), "another machine is pinned".to_owned());
            continue;
        }
        let doubt = journal::read(journal, &doubt_key(&station.peer.node_key))?;
        if let Some(doubt) = identified(home, station.peer).err().or(doubt) {
            reasons.insert(id.to_owned(), doubt.reason().to_owned());
            doubted.get_or_insert(doubt);
            continue;
        }
        let known = compatibility(journal, id)?;
        let machine = Machine {
            applied: known.applied,
            unsupported: known.unsupported,
            ..station.machine.clone()
        };
        let only = BTreeMap::from([(id, machine)]);
        match place(launch.task, launch.needs, launch.portable, &only, None) {
            Ok(placement) => {
                let hour = u8::try_from(launch.now / 3600 % 24).unwrap_or_default();
                let snapshot = journal::read::<observations::Snapshot>(
                    journal,
                    &observation_key(&station.peer.node_key),
                )?;
                let mut worker = worker(
                    journal,
                    station,
                    &active_reservations,
                    hour,
                    snapshot.as_ref(),
                )?;
                crate::health::placement(journal, &station.peer.node_key, launch.now, &mut worker)?;
                let explicit = stored::<bool>(journal, &format!("explicit-only/{id}"))?;
                let observed = ObservedWorker {
                    worker,
                    mode: if explicit {
                        PlacementMode::ExplicitOnly
                    } else {
                        PlacementMode::Auto
                    },
                    observation: snapshot.as_ref().map(|s| s.observation.uptime()),
                };
                let mut policy = AvailabilityPolicy::unrestricted(launch.now.saturating_mul(1000));
                if snapshot.is_some() {
                    policy.max_observation_age_ms = Some(TELEMETRY_FRESH_SECS * 1000);
                }
                if let Err(reason) =
                    check_observed_worker(task, &observed, policy, launch.pinned.is_some())
                {
                    reasons.insert(id.to_owned(), rejection(reason).to_string());
                    hold = Some(match hold {
                        Some(worst) if worst.rank() > reason.rank() => worst,
                        _ => reason,
                    });
                    continue;
                }
                if long_job
                    && observed
                        .observation
                        .is_some_and(|o| o.availability == HostAvailability::AlwaysOn)
                {
                    found.always_on.insert(id);
                }
                found.workers.insert(id, worker);
                found.placed.insert(id, (station, placement.borrowed));
            }
            Err(reason) => {
                reasons.insert(id.to_owned(), reason.to_string());
                unplaced = unplaced.max(reason);
            }
        }
    }
    if found.workers.is_empty() {
        if let Some(reason) = hold {
            return Err(rejection(reason));
        }
        return Err(doubted.map_or_else(|| unplaced.into(), Blocked::Distrusted));
    }
    Ok(found)
}

struct Choices<'a> {
    offers: Vec<Offer<'a>>,
    accounts: BTreeMap<&'a str, Option<String>>,
    refusal: Option<Blocked>,
}

fn choices<'a>(
    journal: &impl Durable,
    launch: &Launch<'_>,
    demand: &Demand,
    wanted: &[&str],
    ranked: Vec<&'a str>,
    eligible: &Eligible<'a>,
    reasons: &mut Reasons,
) -> Result<Choices<'a>, Blocked> {
    orbist_trace::skip!("Pure account choice computation; review_placement records the decision");
    let mut choices = Choices {
        offers: Vec::new(),
        accounts: BTreeMap::new(),
        refusal: None,
    };
    for id in ranked {
        let (Some((station, borrowed)), Some(worker)) =
            (eligible.placed.get(id), eligible.workers.get(id))
        else {
            continue;
        };
        let signed_in: Vec<&str> = station
            .machine
            .signed_in
            .iter()
            .map(String::as_str)
            .collect();
        let candidates = if wanted.is_empty() {
            &signed_in
        } else {
            wanted
        };
        match account(journal, candidates, demand.tokens, launch.task) {
            Ok(chosen) => {
                choices.accounts.insert(id, chosen);
            }
            Err(Blocked::Journal(error)) => return Err(error.into()),
            Err(blocked) => {
                reasons.insert(id.to_owned(), blocked.to_string());
                choices.refusal.get_or_insert(blocked);
                continue;
            }
        }
        let known = context(journal, launch.task, id)?;
        let active = worker
            .agent_slots
            .active
            .saturating_add(worker.build_slots.active);
        let borrowing = u64::try_from(borrowed.len()).unwrap_or(u64::MAX);
        let uptime = if eligible.always_on.contains(id) {
            ", continuously available for 72 hours"
        } else {
            ""
        };
        reasons.insert(
            id.to_owned(),
            format!(
                "eligible, {} agent and {} build slots occupied{uptime}",
                worker.agent_slots.active, worker.build_slots.active
            ),
        );
        choices.offers.push(Offer {
            id,
            quality: worker.quality,
            expected_retries: 0,
            cost: borrowing
                .saturating_mul(BORROWING)
                .saturating_add(u64::from(active)),
            warm: known.authorized.then_some(Session::Authorized),
            local_files: known.local_files,
        });
    }
    Ok(choices)
}

fn select_machine(
    journal: &mut impl Durable,
    home: &Coordinator,
    launch: &Launch<'_>,
    stations: &[Station<'_>],
    small: &mut dyn Judge,
) -> Result<Routed, Blocked> {
    orbist_trace::skip!("Thin wrapper over review_placement, which records the decision");
    review_placement(journal, home, launch, stations, small).decision
}

pub fn admit(
    journal: &mut impl Durable,
    home: &Coordinator,
    launch: &Launch<'_>,
    stations: &[Station<'_>],
    small: &mut dyn Judge,
) -> Result<Routed, Blocked> {
    orbist_trace::event!("routing.admitted", "task": launch.task);
    let routed = route(journal, home, launch, stations, small)?;
    journal.record(&claim_at(launch.task, &routed, launch.now)?)?;
    Ok(routed)
}

pub fn review_placement(
    journal: &mut impl Durable,
    home: &Coordinator,
    launch: &Launch<'_>,
    stations: &[Station<'_>],
    small: &mut dyn Judge,
) -> PlacementReview {
    orbist_trace::event!("routing.reviewed", "task": launch.task);
    let mut reasons = Reasons::new();
    let decision = resolve(journal, home, launch, stations, small, &mut reasons);
    if let Ok(chosen) = &decision
        && let Some(reason) = reasons.get_mut(&chosen.machine)
    {
        reason.insert_str(0, "selected, ");
    }
    let node = decision.as_ref().ok().and_then(|chosen| {
        stations
            .iter()
            .find(|s| s.machine.id == chosen.machine)
            .map(|s| s.peer.node_key.clone())
    });
    PlacementReview {
        decision,
        node,
        reasons,
    }
}

fn resolve(
    journal: &mut impl Durable,
    home: &Coordinator,
    launch: &Launch<'_>,
    stations: &[Station<'_>],
    small: &mut dyn Judge,
    reasons: &mut Reasons,
) -> Result<Routed, Blocked> {
    if routed(journal, launch.task)?.is_some_and(|held| !held.released) {
        return Err(Blocked::Running);
    }
    let Some(chosen) = selection(journal, launch.task)? else {
        return decide(journal, home, launch, stations, small, reasons);
    };
    if launch.pinned.is_some_and(|pin| pin != chosen.machine) {
        return Err(Blocked::MachineGone);
    }
    orbist_trace::event!("machine.pinned", "task": launch.task, "machine": chosen.machine,
        "model": chosen.model);
    available(journal, &chosen, stations)?;
    let mut needs = launch.needs.to_vec();
    needs.push(Need::Account(chosen.account.clone()));
    let exact = Launch {
        needs: &needs,
        pinned: Some(&chosen.machine),
        ..*launch
    };
    decide(journal, home, &exact, stations, small, reasons).map_err(|blocked| match blocked {
        Blocked::Held(HoldReason::AtCapacity) => Blocked::Exhausted,
        other => other,
    })
}

fn decide(
    journal: &mut impl Durable,
    home: &Coordinator,
    launch: &Launch<'_>,
    stations: &[Station<'_>],
    small: &mut dyn Judge,
    reasons: &mut Reasons,
) -> Result<Routed, Blocked> {
    let mut demand = demand(journal, launch.task)?;
    let background = matches!(demand.priority, Priority::Background { .. });
    if background {
        demand.priority = Priority::Background {
            opted_in: backlog(journal)?,
        };
    }
    if yields(journal, launch, demand.urgency)? {
        return Err(Blocked::Yielding);
    }

    let task = Task {
        required_permissions: PERMISSIONS,
        config: CONFIG,
        pinned_machine: launch.pinned,
        kind: demand.kind,
        priority: demand.priority,
        demand: demand.resources,
    };
    let mut eligible = eligible(journal, home, launch, stations, &task, reasons)?;
    let ranked = rank(&task, &eligible.workers).map_err(Blocked::Held)?;
    let wanted: Vec<&str> = launch
        .needs
        .iter()
        .filter_map(|need| match need {
            Need::Account(account) => Some(account.as_str()),
            Need::Capability(_) | Need::Setting { .. } => None,
        })
        .collect();
    let Choices {
        mut offers,
        mut accounts,
        refusal,
    } = choices(
        journal, launch, &demand, &wanted, ranked, &eligible, reasons,
    )?;
    if let Some(quality) = offers.iter().map(|offer| offer.quality).max()
        && offers
            .iter()
            .any(|offer| offer.quality == quality && eligible.always_on.contains(offer.id))
    {
        offers.retain(|offer| offer.quality == quality && eligible.always_on.contains(offer.id));
    }
    let tied = leaders(&offers);
    let ids: Vec<&str> = tied.iter().map(|pick| pick.id).collect();
    let chosen = if small.legacy_worker_judgment() {
        let subject =
            serde_json::to_string(&(launch.task, &wanted, &demand)).map_err(ReplicaError::from)?;
        let revision = policy_revision(journal, POLICY)?;
        judge(journal, small, &subject, revision, &ids)?
    } else {
        ids.first().copied()
    };
    let Some(pick) = tied.into_iter().find(|pick| Some(pick.id) == chosen) else {
        return Err(refusal.unwrap_or(Blocked::Held(HoldReason::NoWorkers)));
    };
    let account = accounts.remove(pick.id).flatten();
    let model = match account.as_deref().map(|slot| launch_model(journal, slot)) {
        None | Some(Err(SlotError::Unselected)) => None,
        Some(chosen) => Some(chosen?),
    };
    if orbist_trace::enabled()
        && let Some(offer) = offers.iter().find(|offer| offer.id == pick.id)
    {
        orbist_trace::event!("machine.selected", "task": launch.task, "machine": pick.id,
            "pinned": launch.pinned.is_some(), "offers": offers.len(), "leaders": ids.len(),
            "quality": offer.quality, "cost": offer.cost, "reuse_session": pick.reuse_session,
            "local_files": offer.local_files, "slot": account, "model": model.as_ref().map(|m| &m.name));
    }
    Ok(Routed {
        machine: pick.id.to_owned(),
        borrowed: eligible
            .placed
            .remove(pick.id)
            .map_or_else(Vec::new, |(_, borrowed)| borrowed),
        account,
        model,
        reuse_session: pick.reuse_session,
        kind: demand.kind,
        resources: demand.resources,
        urgency: demand.urgency,
        background,
        released: false,
    })
}

pub fn route(
    journal: &mut impl Durable,
    home: &Coordinator,
    launch: &Launch<'_>,
    stations: &[Station<'_>],
    small: &mut dyn Judge,
) -> Result<Routed, Blocked> {
    reclaim_expired(journal, launch.now)?;
    select_machine(journal, home, launch, stations, small).inspect_err(|blocked| {
        let reason = match blocked {
            Blocked::Running => return,
            Blocked::Held(reason) => held(*reason),
            Blocked::Distrusted(doubt) => doubt.reason(),
            Blocked::Withdrawn(reason) => reason.reason(),
            Blocked::Refused(_) => "refused",
            Blocked::Unplaced(_) => "unplaced",
            Blocked::Yielding => "higher priority",
            Blocked::MachineGone => "machine unavailable",
            Blocked::ExplicitOnly => "explicit selection required",
            Blocked::ModelGone | Blocked::Model(_) => "model unavailable",
            Blocked::LeaseElsewhere => "login held elsewhere",
            Blocked::OutOfScope => "account out of scope",
            Blocked::Exhausted => "capacity exhausted",
            Blocked::OverBudget => "over budget",
            Blocked::Shortage => "quota shortfall",
            Blocked::Journal(_) => "journal",
        };
        orbist_trace::event!("machine.blocked", "task": launch.task, "reason": reason);
    })
}
