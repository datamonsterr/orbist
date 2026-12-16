use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{HoldReason, Task, Worker};

#[must_use]
pub fn busy(running: u32, heavy_slots: u32, pending: u32) -> u32 {
    orbist_trace::skip!("Pure predicate over the availability state");
    running.max(heavy_slots).saturating_add(pending)
}

pub const WINDOW_MS: u64 = 72 * 60 * 60 * 1000;
pub const OFF_GAP_MS: u64 = 20 * 60 * 1000;
pub const HEARTBEAT_MS: u64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostAvailability {
    AlwaysOn,
    Sleeps,
    Learning,
}

impl HostAvailability {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        orbist_trace::skip!(
            "HostAvailability::as_str is a pure read over its arguments and records nothing"
        );
        match self {
            Self::AlwaysOn => "always_on",
            Self::Sleeps => "sleeps",
            Self::Learning => "learning",
        }
    }

    const fn preference_rank(self) -> u8 {
        orbist_trace::skip!(
            "HostAvailability::preference_rank is a pure read over its arguments and records nothing"
        );
        match self {
            Self::AlwaysOn => 3,
            Self::Learning => 2,
            Self::Sleeps => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwakeLog {
    pub since_ms: u64,
    pub last_ms: u64,
    pub last_off: Option<(u64, u64)>,
}

impl AwakeLog {
    #[must_use]
    pub const fn new(now_ms: u64) -> Self {
        orbist_trace::skip!(
            "AwakeLog::new only builds an in-memory value and no transition happens"
        );
        Self {
            since_ms: now_ms,
            last_ms: now_ms,
            last_off: None,
        }
    }

    pub fn observe(&mut self, now_ms: u64) -> bool {
        orbist_trace::skip!("Per-heartbeat observation append that runs frequently");
        let Some(step) = now_ms.checked_sub(self.last_ms) else {
            self.last_ms = now_ms;
            return false;
        };
        self.last_ms = now_ms;
        if step >= OFF_GAP_MS {
            self.last_off = Some((now_ms - step, now_ms));
            return true;
        }
        false
    }

    #[must_use]
    pub fn classify(&self, now_ms: u64) -> HostAvailability {
        orbist_trace::skip!(
            "AwakeLog::classify is a pure decision or conversion and the caller records the outcome"
        );
        if let Some((_, end)) = self.last_off
            && now_ms.checked_sub(end).is_none_or(|ago| ago < WINDOW_MS)
        {
            return HostAvailability::Sleeps;
        }
        if now_ms
            .checked_sub(self.since_ms)
            .is_some_and(|covered| covered >= WINDOW_MS)
        {
            HostAvailability::AlwaysOn
        } else {
            HostAvailability::Learning
        }
    }

    #[must_use]
    pub fn class_at(&self, now_ms: u64) -> HostAvailability {
        orbist_trace::skip!("Pure classification at a point in time");
        let mut snapshot = self.clone();
        snapshot.observe(now_ms);
        snapshot.classify(now_ms)
    }

    #[must_use]
    pub fn observation_at(&self, now_ms: u64) -> AvailabilityObservation {
        orbist_trace::skip!("Pure lookup of an observation at a point in time");
        AvailabilityObservation {
            availability: self.class_at(now_ms),
            observed_at_ms: self.last_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailabilityObservation {
    pub availability: HostAvailability,
    pub observed_at_ms: u64,
}

impl AvailabilityObservation {
    #[must_use]
    pub const fn new(availability: HostAvailability, observed_at_ms: u64) -> Self {
        orbist_trace::skip!(
            "AvailabilityObservation::new only builds an in-memory value and no transition happens"
        );
        Self {
            availability,
            observed_at_ms,
        }
    }

    #[must_use]
    pub const fn freshness(self, now_ms: u64, max_age_ms: u64) -> ObservationFreshness {
        orbist_trace::skip!(
            "AvailabilityObservation::freshness is a pure read over its arguments and records nothing"
        );
        match now_ms.checked_sub(self.observed_at_ms) {
            Some(age_ms) if age_ms <= max_age_ms => ObservationFreshness::Fresh { age_ms },
            Some(age_ms) => ObservationFreshness::Stale { age_ms },
            None => ObservationFreshness::Future,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationFreshness {
    Fresh { age_ms: u64 },
    Stale { age_ms: u64 },
    Future,
    Missing,
}

impl ObservationFreshness {
    #[must_use]
    pub const fn is_fresh(self) -> bool {
        orbist_trace::skip!(
            "ObservationFreshness::is_fresh is a pure read over its arguments and records nothing"
        );
        matches!(self, Self::Fresh { .. })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlacementMode {
    #[default]
    Auto,
    ExplicitOnly,
    Paused,
}

#[derive(Debug, Clone, Copy)]
pub struct ObservedWorker<'a> {
    pub worker: Worker<'a>,
    pub mode: PlacementMode,
    pub observation: Option<AvailabilityObservation>,
}

impl<'a> ObservedWorker<'a> {
    #[must_use]
    pub const fn new(worker: Worker<'a>) -> Self {
        orbist_trace::skip!(
            "ObservedWorker < 'a >::new only builds an in-memory value and no transition happens"
        );
        Self {
            worker,
            mode: PlacementMode::Auto,
            observation: None,
        }
    }

    #[must_use]
    pub const fn freshness(&self, now_ms: u64, max_age_ms: u64) -> ObservationFreshness {
        orbist_trace::skip!(
            "ObservedWorker < 'a >::freshness is a pure read over its arguments and records nothing"
        );
        match self.observation {
            Some(obs) => obs.freshness(now_ms, max_age_ms),
            None => ObservationFreshness::Missing,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvailabilityPolicy {
    pub now_ms: u64,
    pub max_observation_age_ms: Option<u64>,
    pub require_always_on: bool,
    pub prefer_always_on: bool,
}

impl AvailabilityPolicy {
    #[must_use]
    pub const fn new(now_ms: u64) -> Self {
        orbist_trace::skip!(
            "AvailabilityPolicy::new only builds an in-memory value and no transition happens"
        );
        Self {
            now_ms,
            max_observation_age_ms: Some(OFF_GAP_MS),
            require_always_on: false,
            prefer_always_on: true,
        }
    }

    #[must_use]
    pub const fn unrestricted(now_ms: u64) -> Self {
        orbist_trace::skip!("Builds a policy value with no restrictions");
        Self {
            now_ms,
            max_observation_age_ms: None,
            require_always_on: false,
            prefer_always_on: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementHold {
    Router(HoldReason),
    ExplicitOnly,
    MissingObservation,
    StaleObservation,
    NotAlwaysOn,
}

impl PlacementHold {
    const fn rank(self) -> u8 {
        orbist_trace::skip!(
            "PlacementHold::rank is a pure read over its arguments and records nothing"
        );
        match self {
            Self::Router(HoldReason::NoWorkers) => 0,
            Self::Router(HoldReason::UnknownPin) => 1,
            Self::Router(HoldReason::Untrusted) => 2,
            Self::Router(HoldReason::PermissionDenied) => 3,
            Self::Router(HoldReason::IncompatibleConfig) => 4,
            Self::Router(HoldReason::Offline) => 5,
            Self::Router(HoldReason::TailscaleDisconnected) => 6,
            Self::Router(HoldReason::Paused) => 7,
            Self::ExplicitOnly => 8,
            Self::MissingObservation => 9,
            Self::StaleObservation => 10,
            Self::NotAlwaysOn => 11,
            Self::Router(HoldReason::BackgroundNotOptedIn) => 12,
            Self::Router(HoldReason::Battery) => 13,
            Self::Router(HoldReason::Thermal) => 14,
            Self::Router(HoldReason::OutsideSchedule) => 15,
            Self::Router(HoldReason::CpuLimit) => 16,
            Self::Router(HoldReason::RamLimit) => 17,
            Self::Router(HoldReason::DiskLimit) => 18,
            Self::Router(HoldReason::NetworkLimit) => 19,
            Self::Router(HoldReason::GpuLimit) => 20,
            Self::Router(HoldReason::AtCapacity) => 21,
            Self::Router(HoldReason::InteractiveReserve) => 22,
        }
    }
}

impl PartialOrd for PlacementHold {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        orbist_trace::skip!(
            "<PlacementHold as PartialOrd>::partial_cmp is a pure read over its arguments and records nothing"
        );
        Some(self.cmp(other))
    }
}

impl Ord for PlacementHold {
    fn cmp(&self, other: &Self) -> Ordering {
        orbist_trace::skip!(
            "<PlacementHold as Ord>::cmp is a pure read over its arguments and records nothing"
        );
        self.rank().cmp(&other.rank())
    }
}

pub fn select_machine_with_availability<'id>(
    task: &Task<'_>,
    workers: &BTreeMap<&'id str, ObservedWorker<'_>>,
    policy: AvailabilityPolicy,
) -> Result<&'id str, PlacementHold> {
    orbist_trace::skip!(
        "select_machine_with_availability is a pure decision or conversion and the caller records the outcome"
    );
    if let Some(pin) = task.pinned_machine {
        let (&id, observed) = workers
            .get_key_value(pin)
            .ok_or(PlacementHold::Router(HoldReason::UnknownPin))?;
        let worker = check_observed_worker(task, observed, policy, true)?;
        let pinned_map = BTreeMap::from([(id, worker)]);
        return crate::select_machine(task, &pinned_map).map_err(PlacementHold::Router);
    }

    let mut hold = PlacementHold::Router(HoldReason::NoWorkers);
    let mut eligible: Vec<(&'id str, Worker<'_>, u8)> = Vec::new();
    for (&id, observed) in workers {
        match check_observed_worker(task, observed, policy, false) {
            Ok(worker) => {
                let avail_rank = if policy.prefer_always_on {
                    observed
                        .observation
                        .map_or(0, |obs| obs.availability.preference_rank())
                } else {
                    0
                };
                eligible.push((id, worker, avail_rank));
            }
            Err(reason) => hold = hold.max(reason),
        }
    }

    let Some(best_tier) = eligible
        .iter()
        .map(|(_, worker, avail_rank)| (worker.quality, *avail_rank))
        .max()
    else {
        return Err(hold);
    };

    let top_tier: BTreeMap<&'id str, Worker<'_>> = eligible
        .into_iter()
        .filter(|(_, worker, avail_rank)| (worker.quality, *avail_rank) == best_tier)
        .map(|(id, worker, _)| (id, worker))
        .collect();
    crate::select_machine(task, &top_tier).map_err(PlacementHold::Router)
}

pub fn check_observed_worker<'a>(
    task: &Task<'_>,
    observed: &ObservedWorker<'a>,
    policy: AvailabilityPolicy,
    pinned: bool,
) -> Result<Worker<'a>, PlacementHold> {
    orbist_trace::skip!(
        "check_observed_worker is a pure decision or conversion and the caller records the outcome"
    );
    let mut effective = observed.worker;
    if observed.mode == PlacementMode::Paused {
        effective.admission.paused = true;
    }

    let router_result = crate::check_eligibility(task, &effective);
    if let Err(reason) = router_result
        && reason <= HoldReason::Paused
    {
        return Err(PlacementHold::Router(reason));
    }

    if !pinned && observed.mode == PlacementMode::ExplicitOnly {
        return Err(PlacementHold::ExplicitOnly);
    }

    if let Some(max_age_ms) = policy.max_observation_age_ms {
        match observed.freshness(policy.now_ms, max_age_ms) {
            ObservationFreshness::Fresh { .. } => {}
            ObservationFreshness::Missing => return Err(PlacementHold::MissingObservation),
            ObservationFreshness::Stale { .. } | ObservationFreshness::Future => {
                return Err(PlacementHold::StaleObservation);
            }
        }
    }

    if policy.require_always_on
        && !matches!(
            observed.observation,
            Some(AvailabilityObservation {
                availability: HostAvailability::AlwaysOn,
                ..
            })
        )
    {
        return Err(PlacementHold::NotAlwaysOn);
    }

    router_result
        .map(|_| effective)
        .map_err(PlacementHold::Router)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Admission, Connection, Priority, Resources, Slots, WorkKind};

    const MIN: u64 = 60 * 1000;
    const HOUR: u64 = 60 * MIN;
    const T0: u64 = 1_800_000_000_000;

    const TASK: Task<'_> = Task {
        required_permissions: &["repo:read", "task:run"],
        config: "build-v2",
        pinned_machine: None,
        kind: WorkKind::Agent,
        priority: Priority::Interactive,
        demand: Resources {
            cpu_millicores: 0,
            ram_mib: 0,
            disk_mib: 0,
            network_kbps: 0,
            gpu_milli_devices: 0,
        },
    };

    const READY: Worker<'_> = Worker {
        permissions: &["task:run", "repo:read", "cache:write"],
        config: Some("build-v2"),
        trusted: true,
        connection: Connection::Remote {
            online: true,
            tailscale_connected: true,
        },
        agent_slots: Slots {
            active: 1,
            capacity: 2,
            interactive_reserve: 0,
        },
        build_slots: Slots {
            active: 0,
            capacity: 1,
            interactive_reserve: 0,
        },
        admission: Admission::UNRESTRICTED,
        quality: 0,
    };

    fn beat(log: &mut AwakeLog, from: u64, to: u64) {
        let mut t = from;
        while t <= to {
            assert!(
                !log.observe(t),
                "an awake heartbeat at {t} read as an off period"
            );
            t += HEARTBEAT_MS;
        }
    }

    fn observed(
        worker: Worker<'_>,
        mode: PlacementMode,
        availability: Option<(HostAvailability, u64)>,
    ) -> ObservedWorker<'_> {
        ObservedWorker {
            worker,
            mode,
            observation: availability.map(|(a, ts)| AvailabilityObservation::new(a, ts)),
        }
    }

    #[test]
    fn a_new_machine_learns_for_72_hours_then_reads_always_on() {
        let mut log = AwakeLog::new(T0);
        assert_eq!(log.classify(T0), HostAvailability::Learning);
        beat(&mut log, T0, T0 + 72 * HOUR - MIN);
        assert_eq!(
            log.classify(T0 + 72 * HOUR - MIN),
            HostAvailability::Learning
        );
        beat(
            &mut log,
            T0 + 72 * HOUR - MIN + HEARTBEAT_MS,
            T0 + 72 * HOUR + HEARTBEAT_MS,
        );
        assert_eq!(log.classify(T0 + 72 * HOUR), HostAvailability::AlwaysOn);
    }

    #[test]
    fn a_laptop_night_reads_sleeps_for_72_hours_after_it_woke() {
        let mut log = AwakeLog::new(T0);
        beat(&mut log, T0, T0 + 100 * HOUR);
        assert_eq!(log.classify(T0 + 100 * HOUR), HostAvailability::AlwaysOn);
        let woke = T0 + 109 * HOUR;
        assert!(log.observe(woke));
        assert_eq!(log.last_off, Some((T0 + 100 * HOUR, woke)));
        assert_eq!(log.classify(woke), HostAvailability::Sleeps);
        beat(&mut log, woke + HEARTBEAT_MS, woke + 72 * HOUR);
        assert_eq!(
            log.classify(woke + 72 * HOUR - MIN),
            HostAvailability::Sleeps
        );
        assert_eq!(log.classify(woke + 72 * HOUR), HostAvailability::AlwaysOn);
    }

    #[test]
    fn a_short_nap_or_a_quick_restart_is_not_an_off_period() {
        let mut log = AwakeLog::new(T0);
        beat(&mut log, T0, T0 + 72 * HOUR);
        assert!(!log.observe(T0 + 72 * HOUR + 19 * MIN));
        assert_eq!(
            log.classify(T0 + 72 * HOUR + 19 * MIN),
            HostAvailability::AlwaysOn
        );
        assert!(log.observe(T0 + 72 * HOUR + 39 * MIN));
        assert_eq!(
            log.classify(T0 + 72 * HOUR + 39 * MIN),
            HostAvailability::Sleeps
        );
    }

    #[test]
    fn a_clock_step_back_is_never_an_off_period_and_a_forward_one_is_counted() {
        let mut log = AwakeLog::new(T0);
        beat(&mut log, T0, T0 + 80 * HOUR);
        assert!(!log.observe(T0 + 79 * HOUR));
        assert_eq!(log.last_ms, T0 + 79 * HOUR);
        assert!(!log.observe(T0 + 79 * HOUR + HEARTBEAT_MS));
        assert_eq!(
            log.classify(T0 + 79 * HOUR + HEARTBEAT_MS),
            HostAvailability::AlwaysOn
        );
        assert!(log.observe(T0 + 79 * HOUR + HEARTBEAT_MS + 25 * MIN));
        assert_eq!(
            log.classify(T0 + 79 * HOUR + HEARTBEAT_MS + 25 * MIN),
            HostAvailability::Sleeps
        );
    }

    #[test]
    fn times_in_the_future_never_read_always_on() {
        let log = AwakeLog {
            since_ms: T0,
            last_ms: T0 + 100 * HOUR,
            last_off: Some((T0 + 90 * HOUR, T0 + 100 * HOUR)),
        };
        assert_eq!(log.classify(T0 + 80 * HOUR), HostAvailability::Sleeps);
        assert_eq!(
            AwakeLog::new(T0 + HOUR).classify(T0),
            HostAvailability::Learning
        );
    }

    #[test]
    fn a_machine_that_just_woke_reads_sleeps_before_its_next_heartbeat() {
        let mut log = AwakeLog::new(T0);
        beat(&mut log, T0, T0 + WINDOW_MS);
        let last = log.last_ms;
        assert_eq!(log.class_at(last + MIN), HostAvailability::AlwaysOn);
        assert_eq!(log.class_at(last + 9 * HOUR), HostAvailability::Sleeps);
        assert_eq!(log.last_ms, last);
        let obs = log.observation_at(last + 9 * HOUR);
        assert_eq!(obs.availability, HostAvailability::Sleeps);
        assert_eq!(obs.observed_at_ms, last);
    }

    #[test]
    fn explicit_only_skips_auto_placement_but_allows_valid_pin() {
        let now = T0 + HOUR;
        let policy = AvailabilityPolicy::new(now);
        let laptop = observed(
            Worker {
                quality: 5,
                ..READY
            },
            PlacementMode::ExplicitOnly,
            Some((HostAvailability::AlwaysOn, now)),
        );
        let desktop = observed(
            READY,
            PlacementMode::Auto,
            Some((HostAvailability::AlwaysOn, now)),
        );
        let workers = BTreeMap::from([("laptop", laptop), ("desktop", desktop)]);

        assert_eq!(
            select_machine_with_availability(&TASK, &workers, policy),
            Ok("desktop")
        );

        let pinned = Task {
            pinned_machine: Some("laptop"),
            ..TASK
        };
        assert_eq!(
            select_machine_with_availability(&pinned, &workers, policy),
            Ok("laptop")
        );

        let only_explicit = BTreeMap::from([("laptop", laptop)]);
        assert_eq!(
            select_machine_with_availability(&TASK, &only_explicit, policy),
            Err(PlacementHold::ExplicitOnly)
        );
    }

    #[test]
    fn paused_mode_blocks_both_auto_and_pinned_placement() {
        let now = T0 + HOUR;
        let policy = AvailabilityPolicy::new(now);
        let paused = observed(
            READY,
            PlacementMode::Paused,
            Some((HostAvailability::AlwaysOn, now)),
        );
        let workers = BTreeMap::from([("paused", paused)]);
        assert_eq!(
            select_machine_with_availability(&TASK, &workers, policy),
            Err(PlacementHold::Router(HoldReason::Paused))
        );
        let pinned = Task {
            pinned_machine: Some("paused"),
            ..TASK
        };
        assert_eq!(
            select_machine_with_availability(&pinned, &workers, policy),
            Err(PlacementHold::Router(HoldReason::Paused))
        );
    }

    #[test]
    fn observation_freshness_rejects_stale_missing_and_future_readings() {
        let now = T0 + HOUR;
        let policy = AvailabilityPolicy::new(now);
        let fresh = observed(
            READY,
            PlacementMode::Auto,
            Some((HostAvailability::AlwaysOn, now - OFF_GAP_MS)),
        );
        let stale = observed(
            Worker {
                quality: 10,
                ..READY
            },
            PlacementMode::Auto,
            Some((HostAvailability::AlwaysOn, now - OFF_GAP_MS - 1)),
        );
        let future = observed(
            READY,
            PlacementMode::Auto,
            Some((HostAvailability::AlwaysOn, now + 1)),
        );
        let missing = ObservedWorker::new(READY);

        assert!(fresh.freshness(now, OFF_GAP_MS).is_fresh());
        assert_eq!(
            stale.freshness(now, OFF_GAP_MS),
            ObservationFreshness::Stale {
                age_ms: OFF_GAP_MS + 1
            }
        );
        assert_eq!(
            future.freshness(now, OFF_GAP_MS),
            ObservationFreshness::Future
        );
        assert_eq!(
            missing.freshness(now, OFF_GAP_MS),
            ObservationFreshness::Missing
        );

        let workers = BTreeMap::from([("stale", stale), ("fresh", fresh)]);
        assert_eq!(
            select_machine_with_availability(&TASK, &workers, policy),
            Ok("fresh")
        );
        assert_eq!(
            select_machine_with_availability(
                &Task {
                    pinned_machine: Some("stale"),
                    ..TASK
                },
                &workers,
                policy,
            ),
            Err(PlacementHold::StaleObservation)
        );
        assert_eq!(
            select_machine_with_availability(&TASK, &BTreeMap::from([("future", future)]), policy,),
            Err(PlacementHold::StaleObservation)
        );
        assert_eq!(
            select_machine_with_availability(
                &TASK,
                &BTreeMap::from([("missing", missing)]),
                policy,
            ),
            Err(PlacementHold::MissingObservation)
        );
    }

    #[test]
    fn prefers_always_on_after_project_quality_and_before_slot_load() {
        let now = T0 + HOUR;
        let policy = AvailabilityPolicy::new(now);
        let idle_sleeper = observed(
            Worker {
                agent_slots: Slots {
                    active: 0,
                    capacity: 4,
                    interactive_reserve: 0,
                },
                ..READY
            },
            PlacementMode::Auto,
            Some((HostAvailability::Sleeps, now)),
        );
        let busy_always_on = observed(
            Worker {
                agent_slots: Slots {
                    active: 3,
                    capacity: 4,
                    interactive_reserve: 0,
                },
                ..READY
            },
            PlacementMode::Auto,
            Some((HostAvailability::AlwaysOn, now)),
        );
        let workers = BTreeMap::from([("sleeper", idle_sleeper), ("server", busy_always_on)]);
        assert_eq!(
            select_machine_with_availability(&TASK, &workers, policy),
            Ok("server")
        );

        let high_quality_sleeper = ObservedWorker {
            worker: Worker {
                quality: 2,
                ..idle_sleeper.worker
            },
            ..idle_sleeper
        };
        let workers = BTreeMap::from([
            ("sleeper", high_quality_sleeper),
            ("server", busy_always_on),
        ]);
        assert_eq!(
            select_machine_with_availability(&TASK, &workers, policy),
            Ok("sleeper")
        );

        let strict = AvailabilityPolicy {
            require_always_on: true,
            ..policy
        };
        assert_eq!(
            select_machine_with_availability(&TASK, &workers, strict),
            Ok("server")
        );
        assert_eq!(
            select_machine_with_availability(
                &Task {
                    pinned_machine: Some("sleeper"),
                    ..TASK
                },
                &workers,
                strict,
            ),
            Err(PlacementHold::NotAlwaysOn)
        );
    }

    #[test]
    fn preserves_router_policy_precedence_and_furthest_hold_reason() {
        let now = T0 + HOUR;
        let policy = AvailabilityPolicy::new(now);

        let untrusted_explicit = ObservedWorker {
            worker: Worker {
                trusted: false,
                ..READY
            },
            mode: PlacementMode::ExplicitOnly,
            observation: None,
        };
        assert_eq!(
            select_machine_with_availability(
                &Task {
                    pinned_machine: Some("untrusted"),
                    ..TASK
                },
                &BTreeMap::from([("untrusted", untrusted_explicit)]),
                policy,
            ),
            Err(PlacementHold::Router(HoldReason::Untrusted))
        );

        let full = observed(
            Worker {
                agent_slots: Slots {
                    active: 2,
                    capacity: 2,
                    interactive_reserve: 0,
                },
                ..READY
            },
            PlacementMode::Auto,
            Some((HostAvailability::AlwaysOn, now)),
        );
        let explicit = observed(
            READY,
            PlacementMode::ExplicitOnly,
            Some((HostAvailability::AlwaysOn, now)),
        );
        let workers = BTreeMap::from([("explicit", explicit), ("full", full)]);
        assert_eq!(
            select_machine_with_availability(&TASK, &workers, policy),
            Err(PlacementHold::Router(HoldReason::AtCapacity))
        );
    }

    #[test]
    fn unrestricted_policy_matches_core_select_machine() {
        let workers = BTreeMap::from([
            ("alpha", ObservedWorker::new(READY)),
            (
                "bravo",
                ObservedWorker::new(Worker {
                    agent_slots: Slots {
                        active: 0,
                        capacity: 2,
                        interactive_reserve: 0,
                    },
                    ..READY
                }),
            ),
        ]);
        let core_workers: BTreeMap<_, _> = workers.iter().map(|(&k, v)| (k, v.worker)).collect();
        assert_eq!(
            select_machine_with_availability(&TASK, &workers, AvailabilityPolicy::unrestricted(T0)),
            crate::select_machine(&TASK, &core_workers).map_err(PlacementHold::Router)
        );
    }
}
