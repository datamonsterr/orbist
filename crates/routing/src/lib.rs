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
    /// Slots already occupied, including any reservations known to the caller.
    pub active_slots: u32,
    /// Maximum simultaneous slots. Zero prevents admission.
    pub capacity: u32,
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
    /// The worker has no free slot.
    AtCapacity,
}

/// Returns the eligible machine's ID from a snapshot keyed by unique machine ID.
///
/// A pin considers only the named machine and reports its first failed check.
/// Without a pin, the eligible worker with the lowest occupied fraction wins.
/// Equal fractions break ties by lexicographic machine ID. If every worker fails,
/// the hold reports the failure of the worker that passed the most checks.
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
    let mut selected: Option<(&str, &Worker<'_>)> = None;
    for (&id, worker) in workers {
        match check_eligibility(task, worker) {
            Ok(()) => {
                if selected.is_none_or(|(_, best)| {
                    u64::from(worker.active_slots) * u64::from(best.capacity)
                        < u64::from(best.active_slots) * u64::from(worker.capacity)
                }) {
                    selected = Some((id, worker));
                }
            }
            Err(reason) => hold = hold.max(reason),
        }
    }
    selected.map(|(id, _)| id).ok_or(hold)
}

fn check_eligibility(task: &Task<'_>, worker: &Worker<'_>) -> Result<(), HoldReason> {
    if !worker.trusted {
        Err(HoldReason::Untrusted)
    } else if !task
        .required_permissions
        .iter()
        .all(|permission| worker.permissions.contains(permission))
    {
        Err(HoldReason::PermissionDenied)
    } else if worker.config != Some(task.config) {
        Err(HoldReason::IncompatibleConfig)
    } else {
        match worker.connection {
            Connection::Remote { online: false, .. } => Err(HoldReason::Offline),
            Connection::Remote {
                tailscale_connected: false,
                ..
            } => Err(HoldReason::TailscaleDisconnected),
            _ if worker.active_slots >= worker.capacity => Err(HoldReason::AtCapacity),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TASK: Task<'_> = Task {
        required_permissions: &["repo:read", "task:run"],
        config: "build-v2",
        pinned_machine: None,
    };
    const READY: Worker<'_> = Worker {
        permissions: &["task:run", "repo:read", "cache:write"],
        config: Some("build-v2"),
        trusted: true,
        connection: Connection::Remote {
            online: true,
            tailscale_connected: true,
        },
        active_slots: 1,
        capacity: 2,
    };
    const FULL: Worker<'_> = Worker {
        active_slots: 2,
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
        let quarter_full = Worker {
            active_slots: 2,
            capacity: 8,
            ..READY
        };
        let equally_occupied = Worker {
            capacity: 4,
            ..READY
        };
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
            active_slots: u32::MAX - 1,
            capacity: u32::MAX,
            ..READY
        };
        let bravo = Worker {
            active_slots: u32::MAX - 2,
            capacity: u32::MAX - 1,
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
        let full_local = Worker {
            capacity: local.active_slots,
            ..local
        };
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
                    capacity: 0,
                    active_slots: 0,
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
}
