#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/recorded.rs"]
mod recorded;

use std::fs;

use orbist_engine::{
    health::{
        self, Power,
        host::{
            Consent, DirCache, OsPower, PowerEffects, civil, local_hour, parse_available_mib,
            parse_millidegrees, parse_pmset_battery, parse_vm_stat_mib, pressure, read_pressure,
        },
    },
    setup::TargetOs,
};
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

#[test]
fn local_hour_comes_from_the_platform_clock() {
    let source = Recorded::default()
        .command("date", "07\n".into())
        .command("powershell", "19\r\n".into());
    assert_eq!(local_hour(TargetOs::Linux, &source), Some(7));
    assert_eq!(local_hour(TargetOs::MacOs, &source), Some(7));
    assert_eq!(local_hour(TargetOs::Windows, &source), Some(19));
    let broken = Recorded::default().command("date", "99\n".into());
    assert_eq!(local_hour(TargetOs::Linux, &broken), None);
}

#[test]
fn power_effects_refuse_without_consent_and_run_exact_commands_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let source = Recorded::default()
        .command("systemctl", String::new())
        .command("rtcwake", String::new())
        .command("pmset", String::new())
        .command("rundll32.exe", String::new());

    let mut denied = OsPower::new(&source, TargetOs::Linux, Consent::none(), dir.path().into());
    assert!(!denied.supported());
    assert!(denied.suspend().is_err());
    assert!(denied.wake_at(1_800_000_000).is_err());
    assert_eq!(source.reads(), 0);

    let allowed = Consent::granted(Power {
        wake: true,
        sleep: true,
        hours: None,
    });
    let mut linux = OsPower::new(&source, TargetOs::Linux, allowed, dir.path().into());
    assert!(linux.supported());
    linux.suspend().unwrap();
    linux.wake_at(1_800_000_000).unwrap();
    assert!(source.touched("run systemctl suspend"));
    assert!(source.touched("run rtcwake -m no -t 1800000000"));

    let mut mac = OsPower::new(&source, TargetOs::MacOs, allowed, dir.path().into());
    mac.suspend().unwrap();
    mac.wake_at(1_800_000_000).unwrap();
    assert!(source.touched("run pmset sleepnow"));
    assert!(source.touched("run pmset schedule wake 01/15/27 08:00:00"));

    let mut windows = OsPower::new(&source, TargetOs::Windows, allowed, dir.path().into());
    windows.suspend().unwrap();
    assert!(source.touched("run rundll32.exe powrprof.dll,SetSuspendState 0,1,0"));
    assert!(windows.wake_at(1_800_000_000).is_err());
    assert!(windows.checkpoint());
}

#[test]
fn civil_time_matches_known_instants() {
    assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
    assert_eq!(civil(1_800_000_000), (2027, 1, 15, 8, 0, 0));
    assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0));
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
