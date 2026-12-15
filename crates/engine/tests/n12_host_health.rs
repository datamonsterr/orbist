#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/recorded.rs"]
mod recorded;

use std::fs;

use orbist_engine::{
    health::{
        self,
        host::{
            DirCache, parse_available_mib, parse_millidegrees, parse_pmset_battery,
            parse_vm_stat_mib, pressure, read_pressure,
        },
    },
    setup::TargetOs,
};
use orbist_routing::{Admission, Connection, Slots, Worker};
use recorded::{Recorded, fixture};

fn linux() -> Recorded {
    Recorded::linux()
        .file(
            "/sys/class/power_supply/BAT0/capacity",
            fixture("health/battery"),
        )
        .file(
            "/sys/class/thermal/thermal_zone0/temp",
            fixture("health/thermal"),
        )
}

fn macos() -> Recorded {
    Recorded::macos()
        .command("vm_stat", fixture("macos/vm_stat"))
        .command("pmset", fixture("macos/pmset"))
}

fn windows() -> Recorded {
    Recorded::windows().command("powershell", fixture("windows/pressure.txt"))
}

#[test]
fn pressure_is_read_from_each_platform_source() {
    let reading = read_pressure(TargetOs::Linux, &linux()).unwrap();
    assert_eq!(
        (reading.free_mib, reading.battery_percent, reading.celsius),
        (10_893, Some(87), 47)
    );
    let reading = read_pressure(TargetOs::MacOs, &macos()).unwrap();
    assert_eq!(
        (reading.free_mib, reading.battery_percent),
        (1000, Some(63))
    );
    let reading = read_pressure(TargetOs::Windows, &windows()).unwrap();
    assert_eq!(
        (reading.free_mib, reading.battery_percent),
        (8192, Some(54))
    );
    assert!(read_pressure(TargetOs::Linux, &Recorded::default()).is_err());
    assert!(read_pressure(TargetOs::MacOs, &Recorded::default()).is_err());
    assert!(read_pressure(TargetOs::Windows, &Recorded::default()).is_err());
}

#[test]
fn parsers_reject_malformed_readings() {
    assert_eq!(parse_available_mib("MemTotal: 1 kB\n"), None);
    assert_eq!(parse_millidegrees("hot"), None);
    assert_eq!(parse_vm_stat_mib("no header\n"), None);
    assert_eq!(parse_pmset_battery("Now drawing from 'AC Power'\n"), None);
    assert_eq!(parse_pmset_battery("x 101%;"), None);
}

#[test]
fn a_reading_becomes_routing_pressure_with_safe_defaults() {
    let reading = read_pressure(TargetOs::Linux, &linux()).unwrap();
    let p = pressure(reading, 8, 1, 2);
    assert_eq!(
        (p.agent_limit, p.build_limit, p.agents, p.builds),
        (8, 4, 1, 2)
    );
    assert_eq!(
        (p.free_mib, p.battery_percent, p.celsius),
        (10_893, Some(87), 47)
    );
    assert_eq!(pressure(reading, 0, 0, 0).agent_limit, 1);
}

fn history(agents: u32, builds: u32) -> health::History {
    let reading = read_pressure(TargetOs::Linux, &linux()).unwrap();
    health::History {
        samples: vec![health::Reading {
            sample: health::Sample {
                boot: 1,
                sequence: 1,
                observed: 10,
                revision: 0,
                session: None,
                pressure: pressure(reading, 8, agents, builds),
            },
            received: 10,
        }],
        ..health::History::default()
    }
}

/// `agents` and `builds` are what routing already holds for the machine.
fn constrained(history: &health::History, agents: u32, builds: u32) -> (u32, u32) {
    let slots = |active| Slots {
        active,
        capacity: 8,
        interactive_reserve: 0,
    };
    let mut worker = Worker {
        permissions: &[],
        config: None,
        trusted: true,
        connection: Connection::Local,
        agent_slots: slots(agents),
        build_slots: slots(builds),
        admission: Admission::UNRESTRICTED,
        quality: 0,
    };
    history.constrain(&mut worker);
    (worker.agent_slots.active, worker.build_slots.active)
}

#[test]
fn a_running_agent_makes_the_host_busy_and_raises_agent_slots() {
    let idle = history(0, 0);
    assert_eq!(idle.recommendation(), None);
    assert_eq!(constrained(&idle, 0, 0), (0, 0));
    let running = history(1, 0);
    assert_eq!(running.recommendation(), Some(health::Reason::Busy));
    assert_eq!(constrained(&running, 0, 0), (1, 0));
}

#[test]
fn builds_are_counted_apart_from_agents() {
    let building = history(0, 2);
    assert_eq!(building.recommendation(), Some(health::Reason::Busy));
    assert_eq!(constrained(&building, 0, 0), (0, 2));
    assert_eq!(constrained(&history(3, 1), 0, 0), (3, 1));
}

#[test]
fn live_counts_floor_the_routing_load_and_never_add_to_it() {
    // The same turn is both held by routing and running here: one agent, not two.
    assert_eq!(constrained(&history(1, 1), 1, 1), (1, 1));
    // Routing also knows queued and setup work the live sample cannot see.
    assert_eq!(constrained(&history(1, 0), 3, 2), (3, 2));
    // A live process routing has not yet booked still counts.
    assert_eq!(constrained(&history(2, 0), 1, 0), (2, 0));
}

fn entry(root: &std::path::Path, name: &str, marks: &[&str]) {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("nested")).unwrap();
    fs::write(dir.join("nested/blob"), vec![0u8; 4096]).unwrap();
    for mark in marks {
        fs::write(dir.join(mark), b"").unwrap();
    }
}

#[test]
fn reclaim_removes_only_owned_rebuildable_idle_caches() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    entry(&cache, "1", &[".orbist-cache", ".rebuildable"]);
    entry(&cache, "2", &[".rebuildable"]);
    entry(&cache, "3", &[".orbist-cache"]);
    entry(&cache, "4", &[".orbist-cache", ".rebuildable", ".building"]);
    let outside = root.path().join("outside");
    entry(&outside, "5", &[".orbist-cache", ".rebuildable"]);
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("5"), cache.join("6")).unwrap();

    let mut store = DirCache::new(cache.clone());
    let mut expected = vec![1, 2, 3, 4];
    if cfg!(unix) {
        expected.push(6);
    }
    assert_eq!(store.ids(), expected);
    let ids = store.ids();
    let result = health::reclaim(&mut store, ids);
    assert_eq!(result.bytes, 4096);
    assert!(!cache.join("1").exists());
    for kept in ["2", "3", "4"] {
        assert!(cache.join(kept).exists(), "{kept}");
    }
    assert_eq!(result.skipped[&2], health::Skip::Unsafe);
    assert_eq!(result.skipped[&3], health::Skip::Unsafe);
    assert_eq!(result.skipped[&4], health::Skip::Leased);
    if cfg!(unix) {
        assert_eq!(result.skipped[&6], health::Skip::Unsafe);
        assert!(outside.join("5/nested/blob").exists());
    }
    assert_eq!(
        health::reclaim(&mut store, [99]).skipped[&99],
        health::Skip::Missing
    );
}
