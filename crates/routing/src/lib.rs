//! Deterministic task placement from a caller-supplied worker snapshot.
//!
//! Callers collect worker facts and enforce admission when dispatching. Selection
//! performs no I/O and reserves no capacity.

use std::collections::BTreeMap;

/// Requirements for a task that takes one capacity slot.
#[derive(Debug, Clone, Copy)]
pub struct Task<'a> {
    /// Every listed permission must be granted to the worker for this task.
    pub required_permissions: &'a [&'a str],
    /// Required configuration identity, compared exactly.
    pub config: &'a str,
    /// If present, only this machine ID may run the task.
    pub pinned_machine: Option<&'a str>,
    pub kind: WorkKind,
    pub priority: Priority,
    /// Estimated incremental resources for this task.
    pub demand: Resources,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkKind {
    Agent,
    Build,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Interactive,
    Background { opted_in: bool },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Resources {
    pub cpu_millicores: u64,
    pub ram_mib: u64,
    pub disk_mib: u64,
    pub network_kbps: u64,
    /// GPU compute in thousandths of a device.
    pub gpu_milli_devices: u64,
}

/// Facts about a worker at selection time.
#[derive(Debug, Clone, Copy)]
pub struct Worker<'a> {
    /// Permissions granted for this task, compared exactly.
    pub permissions: &'a [&'a str],
    /// Configuration identity. An unknown identity is ineligible.
    pub config: Option<&'a str>,
    /// Whether the caller trusts the worker.
    pub trusted: bool,
    /// How the worker can be reached for dispatch.
    pub connection: Connection,
    pub agent_slots: Slots,
    pub build_slots: Slots,
    pub admission: Admission,
    /// Project preference for this worker. Higher scores rank first.
    pub quality: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Slots {
    /// Slots already occupied, including any reservations known to the caller.
    pub active: u32,
    /// Maximum simultaneous slots. Zero prevents admission.
    pub capacity: u32,
    /// Number of slots that new background work must leave free.
    pub interactive_reserve: u32,
}

/// Machine conditions and limits after applying presets and user overrides.
#[derive(Debug, Clone, Copy)]
pub struct Admission {
    pub paused: bool,
    /// Whether the battery policy blocks starting work in this snapshot.
    pub battery_blocked: bool,
    /// Whether the thermal policy blocks starting work in this snapshot.
    pub thermal_blocked: bool,
    /// Whether the snapshot falls outside allowed hours.
    pub outside_schedule: bool,
    /// CPU measured in millicores.
    pub cpu: ResourceBudget,
    /// RAM measured in MiB.
    pub ram: ResourceBudget,
    /// Disk measured in MiB.
    pub disk: ResourceBudget,
    /// Network throughput measured in kilobits per second.
    pub network: ResourceBudget,
    /// GPU compute measured in thousandths of a device.
    pub gpu: ResourceBudget,
}

impl Admission {
    pub const UNRESTRICTED: Self = Self {
        paused: false,
        battery_blocked: false,
        thermal_blocked: false,
        outside_schedule: false,
        cpu: ResourceBudget::UNRESTRICTED,
        ram: ResourceBudget::UNRESTRICTED,
        disk: ResourceBudget::UNRESTRICTED,
        network: ResourceBudget::UNRESTRICTED,
        gpu: ResourceBudget::UNRESTRICTED,
    };
}

#[derive(Debug, Clone, Copy)]
pub struct ResourceBudget {
    /// Current usage counted against the effective limit.
    pub used: u64,
    /// Effective cap after applying machine settings.
    pub limit: u64,
    /// Additional physical capacity currently available.
    pub headroom: u64,
}

impl ResourceBudget {
    pub const UNRESTRICTED: Self = Self {
        used: 0,
        limit: u64::MAX,
        headroom: u64::MAX,
    };

    fn fits(self, demand: u64) -> bool {
        demand <= self.headroom
            && self
                .used
                .checked_add(demand)
                .is_some_and(|projected| projected <= self.limit)
    }
}

/// How a worker connects to the dispatcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// The local machine can run work without network access.
    Local,
    /// A remote worker must be online and reachable over Tailscale.
    Remote {
        /// Whether the remote worker is currently online.
        online: bool,
        /// Whether the remote worker is reachable over Tailscale.
        tailscale_connected: bool,
    },
}

/// Why a task cannot currently be placed.
///
/// Worker failures appear in eligibility check order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HoldReason {
    /// The unpinned task has no workers in its snapshot.
    NoWorkers,
    /// The pinned machine is absent from the snapshot.
    UnknownPin,
    /// The worker is not trusted.
    Untrusted,
    /// The worker lacks at least one required permission.
    PermissionDenied,
    /// The worker's configuration is unknown or differs from the task's.
    IncompatibleConfig,
    /// The remote worker is offline.
    Offline,
    /// The remote worker is unreachable over Tailscale.
    TailscaleDisconnected,
    Paused,
    BackgroundNotOptedIn,
    Battery,
    Thermal,
    OutsideSchedule,
    CpuLimit,
    RamLimit,
    DiskLimit,
    NetworkLimit,
    GpuLimit,
    /// The worker has no free slot.
    AtCapacity,
    /// The remaining slots are reserved for interactive work.
    InteractiveReserve,
}

/// Returns the eligible machine's ID from a snapshot keyed by unique machine ID.
///
/// A pin considers only the named machine and reports its first failed check.
/// Without a pin, rank eligible workers by descending project quality, then by
/// the lowest occupied fraction for the task's slot kind, then by machine ID.
/// If every worker fails, report the furthest failed check.
pub fn select_machine<'id>(
    task: &Task<'_>,
    workers: &BTreeMap<&'id str, Worker<'_>>,
) -> Result<&'id str, HoldReason> {
    if let Some(pin) = task.pinned_machine {
        let (&id, worker) = workers.get_key_value(pin).ok_or(HoldReason::UnknownPin)?;
        check_eligibility(task, worker)?;
        return Ok(id);
    }

    let mut hold = HoldReason::NoWorkers;
    let mut selected: Option<(&str, u32, Slots)> = None;
    for (&id, worker) in workers {
        match check_eligibility(task, worker) {
            Ok(slots) => {
                if selected.is_none_or(|(_, quality, best)| {
                    worker.quality > quality
                        || (worker.quality == quality
                            && u64::from(slots.active) * u64::from(best.capacity)
                                < u64::from(best.active) * u64::from(slots.capacity))
                }) {
                    selected = Some((id, worker.quality, slots));
                }
            }
            Err(reason) => hold = hold.max(reason),
        }
    }
    selected.map(|(id, _, _)| id).ok_or(hold)
}

fn check_eligibility(task: &Task<'_>, worker: &Worker<'_>) -> Result<Slots, HoldReason> {
    if !worker.trusted {
        return Err(HoldReason::Untrusted);
    }
    if !task
        .required_permissions
        .iter()
        .all(|permission| worker.permissions.contains(permission))
    {
        return Err(HoldReason::PermissionDenied);
    }
    if worker.config != Some(task.config) {
        return Err(HoldReason::IncompatibleConfig);
    }
    match worker.connection {
        Connection::Remote { online: false, .. } => return Err(HoldReason::Offline),
        Connection::Remote {
            tailscale_connected: false,
            ..
        } => return Err(HoldReason::TailscaleDisconnected),
        _ => {}
    }

    let admission = worker.admission;
    let demand = task.demand;
    let slots = match task.kind {
        WorkKind::Agent => worker.agent_slots,
        WorkKind::Build => worker.build_slots,
    };
    if admission.paused {
        Err(HoldReason::Paused)
    } else if matches!(task.priority, Priority::Background { opted_in: false }) {
        Err(HoldReason::BackgroundNotOptedIn)
    } else if admission.battery_blocked {
        Err(HoldReason::Battery)
    } else if admission.thermal_blocked {
        Err(HoldReason::Thermal)
    } else if admission.outside_schedule {
        Err(HoldReason::OutsideSchedule)
    } else if !admission.cpu.fits(demand.cpu_millicores) {
        Err(HoldReason::CpuLimit)
    } else if !admission.ram.fits(demand.ram_mib) {
        Err(HoldReason::RamLimit)
    } else if !admission.disk.fits(demand.disk_mib) {
        Err(HoldReason::DiskLimit)
    } else if !admission.network.fits(demand.network_kbps) {
        Err(HoldReason::NetworkLimit)
    } else if !admission.gpu.fits(demand.gpu_milli_devices) {
        Err(HoldReason::GpuLimit)
    } else if slots.active >= slots.capacity {
        Err(HoldReason::AtCapacity)
    } else if matches!(task.priority, Priority::Background { .. })
        && slots.active >= slots.capacity.saturating_sub(slots.interactive_reserve)
    {
        Err(HoldReason::InteractiveReserve)
    } else {
        Ok(slots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    const AGENT_SLOTS: Slots = Slots {
        active: 1,
        capacity: 2,
        interactive_reserve: 0,
    };
    const READY: Worker<'_> = Worker {
        permissions: &["task:run", "repo:read", "cache:write"],
        config: Some("build-v2"),
        trusted: true,
        connection: Connection::Remote {
            online: true,
            tailscale_connected: true,
        },
        agent_slots: AGENT_SLOTS,
        build_slots: Slots {
            active: 0,
            capacity: 1,
            interactive_reserve: 0,
        },
        admission: Admission::UNRESTRICTED,
        quality: 0,
    };
    const FULL: Worker<'_> = Worker {
        agent_slots: Slots {
            active: 2,
            ..AGENT_SLOTS
        },
        ..READY
    };
    const OFFLINE: Connection = Connection::Remote {
        online: false,
        tailscale_connected: false,
    };
    const DISCONNECTED: Connection = Connection::Remote {
        online: true,
        tailscale_connected: false,
    };

    #[test]
    fn chooses_least_occupied_fraction_and_breaks_ties_by_machine_id() {
        let mut quarter_full = FULL;
        quarter_full.agent_slots.capacity = 8;
        let mut equally_occupied = READY;
        equally_occupied.agent_slots.capacity = 4;
        let workers = BTreeMap::from([
            ("delta", equally_occupied),
            ("alpha", FULL),
            ("charlie", quarter_full),
            ("bravo", READY),
        ]);
        assert_eq!(select_machine(&TASK, &workers), Ok("charlie"));
    }

    #[test]
    fn compares_large_occupied_fractions_exactly() {
        let alpha = Worker {
            agent_slots: Slots {
                active: u32::MAX - 1,
                capacity: u32::MAX,
                ..AGENT_SLOTS
            },
            ..READY
        };
        let bravo = Worker {
            agent_slots: Slots {
                active: u32::MAX - 2,
                capacity: u32::MAX - 1,
                ..AGENT_SLOTS
            },
            ..READY
        };
        let workers = BTreeMap::from([("alpha", alpha), ("bravo", bravo)]);
        assert_eq!(select_machine(&TASK, &workers), Ok("bravo"));
    }

    #[test]
    fn local_worker_can_run_when_remote_workers_are_unreachable() {
        let remote = Worker {
            connection: DISCONNECTED,
            ..READY
        };
        let local = Worker {
            connection: Connection::Local,
            ..READY
        };
        let workers = BTreeMap::from([("alpha", remote), ("local", local)]);
        assert_eq!(select_machine(&TASK, &workers), Ok("local"));
        let mut full_local = local;
        full_local.agent_slots.capacity = local.agent_slots.active;
        let workers = BTreeMap::from([("local", full_local)]);
        assert_eq!(select_machine(&TASK, &workers), Err(HoldReason::AtCapacity));
    }

    #[test]
    fn pin_selects_only_the_named_worker() {
        let workers = BTreeMap::from([("alpha", READY), ("bravo", READY), ("charlie", FULL)]);
        let select = |pin| {
            select_machine(
                &Task {
                    pinned_machine: Some(pin),
                    ..TASK
                },
                &workers,
            )
        };
        assert_eq!(select("bravo"), Ok("bravo"));
        assert_eq!(select("charlie"), Err(HoldReason::AtCapacity));
        assert_eq!(select("absent"), Err(HoldReason::UnknownPin));
    }

    #[test]
    fn reports_each_eligibility_failure() {
        let cases = [
            (
                Worker {
                    trusted: false,
                    ..READY
                },
                HoldReason::Untrusted,
            ),
            (
                Worker {
                    permissions: &["task:run"],
                    ..READY
                },
                HoldReason::PermissionDenied,
            ),
            (
                Worker {
                    config: Some("build-v1"),
                    ..READY
                },
                HoldReason::IncompatibleConfig,
            ),
            (
                Worker {
                    config: None,
                    ..READY
                },
                HoldReason::IncompatibleConfig,
            ),
            (
                Worker {
                    connection: OFFLINE,
                    ..READY
                },
                HoldReason::Offline,
            ),
            (
                Worker {
                    connection: DISCONNECTED,
                    ..READY
                },
                HoldReason::TailscaleDisconnected,
            ),
            (FULL, HoldReason::AtCapacity),
            (
                Worker {
                    agent_slots: Slots {
                        capacity: 0,
                        active: 0,
                        ..AGENT_SLOTS
                    },
                    ..READY
                },
                HoldReason::AtCapacity,
            ),
        ];
        for (worker, reason) in cases {
            let workers = BTreeMap::from([("alpha", worker)]);
            assert_eq!(select_machine(&TASK, &workers), Err(reason));
        }
    }

    #[test]
    fn reports_the_furthest_failed_check_without_a_pin() {
        let offline_and_full = Worker {
            connection: OFFLINE,
            ..FULL
        };
        let workers = BTreeMap::from([("alpha", FULL), ("bravo", offline_and_full)]);
        assert_eq!(select_machine(&TASK, &workers), Err(HoldReason::AtCapacity));
        let pinned = Task {
            pinned_machine: Some("bravo"),
            ..TASK
        };
        assert_eq!(select_machine(&pinned, &workers), Err(HoldReason::Offline));
    }

    #[test]
    fn holds_without_workers() {
        assert_eq!(
            select_machine(&TASK, &BTreeMap::new()),
            Err(HoldReason::NoWorkers)
        );
    }

    #[test]
    fn places_large_work_on_the_32_gib_machine_even_when_the_4_gib_machine_ranks_first() {
        let machine = |ram_mib, quality| Worker {
            admission: Admission {
                ram: ResourceBudget {
                    used: 2048,
                    limit: ram_mib,
                    headroom: ram_mib - 2048,
                },
                ..Admission::UNRESTRICTED
            },
            quality,
            ..READY
        };
        let workers = BTreeMap::from([
            ("small", machine(4096, 2)),
            ("large", machine(32 * 1024, 1)),
        ]);
        let task = |ram_mib, pinned_machine| Task {
            demand: Resources {
                ram_mib,
                ..Resources::default()
            },
            pinned_machine,
            ..TASK
        };
        assert_eq!(select_machine(&task(2048, None), &workers), Ok("small"));
        assert_eq!(select_machine(&task(2049, None), &workers), Ok("large"));
        assert_eq!(
            select_machine(&task(2049, Some("small")), &workers),
            Err(HoldReason::RamLimit)
        );
    }

    #[test]
    fn rejects_work_exceeding_effective_caps_or_physical_headroom_without_overflow() {
        let task = Task {
            demand: Resources {
                cpu_millicores: 500,
                ram_mib: 1024,
                disk_mib: 100,
                network_kbps: 1000,
                gpu_milli_devices: 250,
            },
            ..TASK
        };
        let admission = Admission {
            cpu: ResourceBudget {
                used: 1000,
                limit: 1500,
                headroom: 3000,
            },
            ram: ResourceBudget {
                used: 2048,
                limit: 4096,
                headroom: 1024,
            },
            disk: ResourceBudget {
                used: 900,
                limit: 1000,
                headroom: 100,
            },
            network: ResourceBudget {
                used: 500,
                limit: 1500,
                headroom: 10000,
            },
            gpu: ResourceBudget {
                used: 250,
                limit: 1000,
                headroom: 250,
            },
            ..Admission::UNRESTRICTED
        };
        let select = |admission| {
            select_machine(
                &task,
                &BTreeMap::from([("laptop", Worker { admission, ..READY })]),
            )
        };
        assert_eq!(select(admission), Ok("laptop"));

        let mut constrained = admission;
        constrained.cpu.limit -= 1;
        assert_eq!(select(constrained), Err(HoldReason::CpuLimit));
        constrained = admission;
        constrained.ram.headroom -= 1;
        assert_eq!(select(constrained), Err(HoldReason::RamLimit));
        constrained = admission;
        constrained.disk.used += 1;
        assert_eq!(select(constrained), Err(HoldReason::DiskLimit));
        constrained = admission;
        constrained.network.limit -= 1;
        assert_eq!(select(constrained), Err(HoldReason::NetworkLimit));
        constrained = admission;
        constrained.gpu.headroom -= 1;
        assert_eq!(select(constrained), Err(HoldReason::GpuLimit));
        constrained = admission;
        constrained.cpu.used = u64::MAX;
        constrained.cpu.limit = u64::MAX;
        assert_eq!(select(constrained), Err(HoldReason::CpuLimit));
    }

    #[test]
    fn laptop_conditions_hold_pinned_work_and_send_unpinned_work_to_the_desktop() {
        let power = Admission::UNRESTRICTED;
        let cases = [
            (
                Admission {
                    paused: true,
                    ..power
                },
                HoldReason::Paused,
            ),
            (
                Admission {
                    battery_blocked: true,
                    ..power
                },
                HoldReason::Battery,
            ),
            (
                Admission {
                    thermal_blocked: true,
                    ..power
                },
                HoldReason::Thermal,
            ),
            (
                Admission {
                    outside_schedule: true,
                    ..power
                },
                HoldReason::OutsideSchedule,
            ),
        ];
        let pinned = Task {
            pinned_machine: Some("laptop"),
            ..TASK
        };
        for (admission, reason) in cases {
            let laptop = Worker {
                connection: Connection::Local,
                admission,
                quality: 1,
                ..READY
            };
            let workers = BTreeMap::from([("laptop", laptop), ("desktop", READY)]);
            assert_eq!(select_machine(&TASK, &workers), Ok("desktop"));
            assert_eq!(select_machine(&pinned, &workers), Err(reason));
        }
    }

    #[test]
    fn background_requires_opt_in_and_leaves_a_slot_for_each_kind_of_interactive_work() {
        let agent_slots = Slots {
            active: 1,
            capacity: 2,
            interactive_reserve: 1,
        };
        let worker = Worker {
            agent_slots,
            build_slots: Slots {
                active: 0,
                ..agent_slots
            },
            ..READY
        };
        let mut workers = BTreeMap::from([("desktop", worker)]);
        let task = |kind, priority| Task {
            kind,
            priority,
            ..TASK
        };
        let waiting = Priority::Background { opted_in: false };
        let enabled = Priority::Background { opted_in: true };
        assert_eq!(
            select_machine(&task(WorkKind::Build, waiting), &workers),
            Err(HoldReason::BackgroundNotOptedIn)
        );
        assert_eq!(
            select_machine(&task(WorkKind::Agent, enabled), &workers),
            Err(HoldReason::InteractiveReserve)
        );
        let mut agent_full = worker;
        agent_full.agent_slots.active = agent_full.agent_slots.capacity;
        workers.insert("desktop", agent_full);
        assert_eq!(
            select_machine(&task(WorkKind::Build, enabled), &workers),
            Ok("desktop")
        );

        workers.insert(
            "desktop",
            Worker {
                build_slots: agent_slots,
                ..worker
            },
        );
        assert_eq!(
            select_machine(&task(WorkKind::Build, enabled), &workers),
            Err(HoldReason::InteractiveReserve)
        );
        for kind in [WorkKind::Agent, WorkKind::Build] {
            assert_eq!(
                select_machine(&task(kind, Priority::Interactive), &workers),
                Ok("desktop")
            );
        }
    }

    #[test]
    fn project_quality_precedes_load_and_an_eligible_pin_takes_precedence() {
        let idle = Worker {
            agent_slots: Slots {
                active: 0,
                ..AGENT_SLOTS
            },
            ..READY
        };
        let preferred = Worker {
            quality: 1,
            ..READY
        };
        let workers = BTreeMap::from([("alpha", idle), ("bravo", preferred)]);
        assert_eq!(select_machine(&TASK, &workers), Ok("bravo"));
        let pinned = Task {
            pinned_machine: Some("alpha"),
            ..TASK
        };
        assert_eq!(select_machine(&pinned, &workers), Ok("alpha"));
    }
}
