use crate::{execution::TELEMETRY_FRESH_SECS, journal};
use orbist_fleet::{Durable, ReplicaError};
use orbist_protocol::NodeKey;
use orbist_routing::{Pressure, Worker};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod host;

pub const HISTORY_LIMIT: usize = 64;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Sample {
    pub boot: u64,
    pub sequence: u64,
    pub observed: u64,
    pub revision: u64,
    pub session: Option<u64>,
    pub pressure: Pressure,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Reading {
    pub sample: Sample,
    pub received: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Update,
    Drain,
    Resume,
    Reclaim,
    LimitConcurrency(u32),
    Wake,
    Sleep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub id: u64,
    pub action: Action,
    pub session: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    Stale,
    Busy,
    Unknown,
    Pressure,
    Conflict,
    Unsupported,
    Disabled,
    OutsideHours,
    NoWork,
    Checkpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Pending,
    Updated(bool),
    Applied,
    Reclaimed { bytes: u64, failed: usize },
    Deferred(Reason),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Record {
    pub attempt: Attempt,
    pub at: u64,
    pub outcome: Outcome,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct History {
    pub samples: Vec<Reading>,
    pub outcomes: Vec<Record>,
    pub disconnected: bool,
    pub drained: bool,
    pub ceiling: Option<u32>,
    #[serde(skip_deserializing)]
    pub power: Power,
    pub power_revision: u64,
    #[serde(skip_deserializing)]
    pub stale: bool,
}

impl History {
    #[must_use]
    pub fn last_contact(&self) -> Option<u64> {
        self.samples.last().map(|r| r.received)
    }
    #[must_use]
    pub fn recommendation(&self) -> Option<Reason> {
        if self.stale {
            return Some(Reason::Stale);
        }
        let p = self.samples.last()?.sample.pressure;
        if p.celsius > p.max_celsius
            || p.battery_percent
                .is_some_and(|b| b < p.min_battery || b > 100)
            || p.free_mib == 0
        {
            return Some(Reason::Pressure);
        }
        (p.agents > 0 || p.builds > 0).then_some(Reason::Busy)
    }
    pub fn constrain(&self, worker: &mut Worker<'_>) {
        worker.admission.paused |= self.drained;
        if let Some(limit) = self.ceiling {
            worker.agent_slots.capacity = worker.agent_slots.capacity.min(limit);
            worker.build_slots.capacity = worker.build_slots.capacity.min(limit);
        }
        if let Some(reading) = self.samples.last() {
            worker.admission.paused |= self.stale;
            reading.sample.pressure.constrain(worker);
        }
    }
}

fn bounded<T>(items: &mut Vec<T>, item: T) {
    items.push(item);
    items.drain(..items.len().saturating_sub(HISTORY_LIMIT));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Busy,
    Unknown,
}

pub struct Device<'a>(&'a NodeKey);
impl<'a> Device<'a> {
    #[must_use]
    pub fn authorized(node: &'a NodeKey, grants: &[NodeKey]) -> Option<Self> {
        grants.contains(node).then_some(Self(node))
    }
    fn key(&self) -> String {
        format!("health/{}", self.0.0)
    }
    pub fn history(&self, db: &impl Durable, now: u64) -> Result<History, ReplicaError> {
        orbist_trace::skip!("Read-only history load; maintain records the outcome");
        let mut state: History = journal::read(db, &self.key())?.unwrap_or_default();
        for record in &mut state.outcomes {
            if matches!(record.attempt.action, Action::Sleep | Action::Wake)
                && record.outcome == Outcome::Pending
            {
                record.outcome = Outcome::Deferred(Reason::Unsupported);
            }
        }
        state.stale = state.disconnected
            || state
                .last_contact()
                .is_none_or(|t| now < t || now - t > TELEMETRY_FRESH_SECS);
        Ok(state)
    }
    fn save(&self, db: &mut impl Durable, state: &History) -> Result<(), ReplicaError> {
        db.record(&[journal::put(self.key(), state)?])
    }
    pub fn receive(
        &self,
        db: &mut impl Durable,
        sample: Sample,
        now: u64,
    ) -> Result<bool, ReplicaError> {
        let mut state = self.history(db, now)?;
        if state.samples.last().is_some_and(|last| {
            now < last.received
                || (sample.boot, sample.sequence) <= (last.sample.boot, last.sample.sequence)
        }) {
            return Ok(false);
        }
        bounded(
            &mut state.samples,
            Reading {
                sample,
                received: now,
            },
        );
        state.disconnected = false;
        self.save(db, &state)?;
        Ok(true)
    }
    pub fn disconnect(&self, db: &mut impl Durable) -> Result<(), ReplicaError> {
        let mut state = self.history(db, 0)?;
        state.disconnected = true;
        self.save(db, &state)
    }
    pub fn maintain(
        &self,
        db: &mut impl Durable,
        attempt: Attempt,
        now: u64,
        check: impl FnOnce() -> Activity,
        apply: impl FnOnce() -> Outcome,
    ) -> Result<Outcome, ReplicaError> {
        orbist_trace::event!("health.maintained", "now": now);
        let mut state = self.history(db, now)?;
        if let Some(previous) = state.outcomes.iter().find(|o| o.attempt.id == attempt.id) {
            return Ok(if previous.attempt == attempt {
                previous.outcome
            } else {
                Outcome::Deferred(Reason::Conflict)
            });
        }
        if state
            .outcomes
            .last()
            .is_some_and(|r| r.attempt.id >= attempt.id)
        {
            return Ok(Outcome::Deferred(Reason::Conflict));
        }
        let reason = match attempt.action {
            Action::Wake | Action::Sleep => Some(Reason::Unsupported),
            _ if state.stale => Some(Reason::Stale),
            Action::Drain | Action::LimitConcurrency(_) => None,
            _ => state.recommendation(),
        }
        .or_else(|| match check() {
            Activity::Idle => None,
            Activity::Busy if attempt.action == Action::Drain => None,
            Activity::Busy => Some(Reason::Busy),
            Activity::Unknown => Some(Reason::Unknown),
        });
        let outcome = if let Some(reason) = reason {
            Outcome::Deferred(reason)
        } else {
            match attempt.action {
                Action::Drain => {
                    state.drained = true;
                    Outcome::Applied
                }
                Action::Resume => {
                    state.drained = false;
                    state.ceiling = None;
                    Outcome::Applied
                }
                Action::LimitConcurrency(limit) => {
                    state.ceiling = Some(limit);
                    state.drained = limit == 0;
                    Outcome::Applied
                }
                _ => {
                    bounded(
                        &mut state.outcomes,
                        Record {
                            attempt,
                            at: now,
                            outcome: Outcome::Pending,
                        },
                    );
                    self.save(db, &state)?;
                    state.outcomes.pop();
                    apply()
                }
            }
        };
        bounded(
            &mut state.outcomes,
            Record {
                attempt,
                at: now,
                outcome,
            },
        );
        self.save(db, &state)?;
        Ok(outcome)
    }

    pub fn settle_pending(
        &self,
        db: &mut impl Durable,
        reclaim: bool,
        outcome: Outcome,
        at: u64,
    ) -> Result<bool, ReplicaError> {
        orbist_trace::event!("health.settled", "reclaim": reclaim, "at": at);
        let mut state = self.history(db, at)?;
        let Some(record) = state.outcomes.iter_mut().rev().find(|record| {
            record.outcome == Outcome::Pending
                && matches!(record.attempt.action, Action::Reclaim) == reclaim
        }) else {
            return Ok(false);
        };
        record.outcome = outcome;
        record.at = at;
        if let (Action::LimitConcurrency(limit), Outcome::Applied) =
            (record.attempt.action, outcome)
        {
            state.ceiling = Some(limit);
            state.drained = limit == 0;
        }
        self.save(db, &state)?;
        Ok(true)
    }
}

pub(crate) fn placement(
    db: &impl Durable,
    node: &NodeKey,
    now: u64,
    worker: &mut Worker<'_>,
) -> Result<(), ReplicaError> {
    Device(node).history(db, now)?.constrain(worker);
    Ok(())
}

pub(crate) fn read_history(
    home: &orbist_fleet::Coordinator,
    node: &NodeKey,
    now: u64,
) -> Result<History, ReplicaError> {
    orbist_trace::skip!("Read-only history load from coordinator journal");
    let mut state: History = journal::get(home, &format!("health/{}", node.0))?.unwrap_or_default();
    state.stale = state.disconnected
        || state
            .last_contact()
            .is_none_or(|t| now < t || now - t > TELEMETRY_FRESH_SECS);
    Ok(state)
}

#[derive(Debug, Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
pub struct CacheEntry {
    pub owned: bool,
    pub contained: bool,
    pub link: bool,
    pub building: bool,
    pub rebuildable: bool,
    pub bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    Missing,
    Leased,
    Unsafe,
    Failed,
}
pub trait CacheStore {
    fn with_exclusive(&mut self, id: u64, allow: fn(&CacheEntry) -> bool) -> Result<u64, Skip>;
}
#[derive(Default)]
pub struct Reclaimed {
    pub bytes: u64,
    pub skipped: BTreeMap<u64, Skip>,
}
pub fn reclaim(cache: &mut impl CacheStore, ids: impl IntoIterator<Item = u64>) -> Reclaimed {
    let mut result = Reclaimed::default();
    for id in ids {
        match cache.with_exclusive(id, |e| {
            e.owned && e.contained && !e.link && !e.building && e.rebuildable
        }) {
            Ok(bytes) => result.bytes = result.bytes.saturating_add(bytes),
            Err(reason) => {
                result.skipped.insert(id, reason);
            }
        }
    }
    result
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct Power {
    pub wake: bool,
    pub sleep: bool,
    pub hours: Option<(u8, u8)>,
}

pub struct Usage {
    pub service: Vec<orbist_cloud::Usage>,
    pub provider: crate::execution::Standing,
}

pub fn usage(
    db: &impl Durable,
    ledger: &orbist_cloud::Ledger,
    account: &str,
    now_ms: u64,
) -> Result<Usage, orbist_cloud::Reason> {
    let service = orbist_cloud::Resource::ALL
        .into_iter()
        .map(|r| ledger.usage(r))
        .collect::<Result<_, _>>()?;
    let provider = crate::execution::standing(db, account, now_ms)
        .map_err(|_| orbist_cloud::Reason::Unavailable)?;
    Ok(Usage { service, provider })
}

pub(crate) fn remote_sample(
    telemetry: &crate::execution::Telemetry,
    capacity: &crate::execution::Capacity,
    observed: u64,
) -> Option<Sample> {
    let ram = *capacity.caps.get(&crate::execution::Gauge::Ram)?;
    Some(Sample {
        boot: 0,
        sequence: observed,
        observed,
        revision: 0,
        session: None,
        pressure: Pressure {
            free_mib: ram.saturating_sub(telemetry.used.ram_mib),
            agent_limit: capacity.agents,
            build_limit: capacity.builds,
            agents: 0,
            builds: 0,
            battery_percent: telemetry.battery_percent,
            min_battery: capacity.min_battery_percent,
            celsius: telemetry.celsius,
            max_celsius: capacity.max_celsius,
        },
    })
}

#[must_use]
pub fn project(
    device: orbist_protocol::cloud::Id,
    history: &History,
) -> orbist_protocol::cloud::HealthView {
    orbist_trace::skip!("Pure projection of history into a health view");
    let mut host = orbist_protocol::cloud::HealthView {
        device,
        last_contact: history.last_contact(),
        stale: history.stale,
        power: "Unknown".into(),
        recommendation: match history.recommendation() {
            Some(Reason::Pressure) => history.samples.last().map_or_else(
                || "Pressure".to_owned(),
                |last| {
                    let p = last.sample.pressure;
                    if p.celsius > p.max_celsius {
                        "Thermal pressure · concurrency reduced".to_owned()
                    } else if p
                        .battery_percent
                        .is_some_and(|b| b < p.min_battery || b > 100)
                    {
                        "Low battery · concurrency reduced".to_owned()
                    } else {
                        "Low memory · concurrency reduced".to_owned()
                    }
                },
            ),
            Some(reason) => format!("{reason:?}"),
            None if history.drained => "Drained · new dispatch paused".to_owned(),
            None => "No adjustment recommended".to_owned(),
        },
        policy: orbist_protocol::cloud::PowerChange {
            device,
            ..orbist_protocol::cloud::PowerChange::default()
        },
        ..orbist_protocol::cloud::HealthView::default()
    };
    if let Some(last) = history.samples.last() {
        let p = last.sample.pressure;
        host.free_memory = Some(p.free_mib);
        host.power = p.battery_percent.map_or_else(
            || "External power".to_owned(),
            |pct| format!("{pct}% battery"),
        );
        let limit = if history.drained {
            0
        } else {
            history.ceiling.unwrap_or(u32::MAX)
        };
        let pressured = history.recommendation() == Some(Reason::Pressure);
        if pressured {
            host.agent_slots = 0;
            host.build_slots = 0;
        } else {
            host.agent_slots = p.agent_limit.min(limit).saturating_sub(p.agents);
            host.build_slots = p.build_limit.min(limit).saturating_sub(p.builds);
        }
    }
    host
}
