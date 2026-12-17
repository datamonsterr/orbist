use super::{Journal, fleet};
use crate::{
    execution::{self, Capacity, Gauge, Preset, Telemetry},
    health,
    inventory::host::System,
    setup::TargetOs,
};
use orbist_fleet::{
    Applied, Coordinator, Installer, ReplicaError, applied_settings, apply_setting,
};
use orbist_routing::{
    Resources,
    presets::{Dimension, Limits, Reading, admission},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Profile {
    Personal,
    Worker,
    Restricted,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Enrollment {
    Discovered,
    Waiting(Profile),
    Paired(Profile),
    Revoked,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub capacity: Capacity,
    pub chosen: Option<Preset>,
    pub enrollment: Option<Enrollment>,
    pub revision: u64,
}

struct FileSetting(PathBuf);
impl Installer for FileSetting {
    fn installed(&self, _: &str) -> Option<String> {
        orbist_trace::skip!("Read back the installed machine policy for verification");
        fs::read_to_string(&self.0).ok()
    }
    fn install(&mut self, _: &str, value: &str) {
        orbist_trace::skip!("Apply verifies the atomic replacement before recording a revision");
        if let Some(dir) = self.0.parent()
            && let Ok(mut file) = tempfile::NamedTempFile::new_in(dir)
            && file.write_all(value.as_bytes()).is_ok()
        {
            drop(file.persist(&self.0));
        }
    }
}

fn recommend(load: u8) -> Preset {
    orbist_trace::skip!("Pure recommendation from measured processor pressure");
    match load {
        0..=29 => Preset::Dedicated,
        30..=69 => Preset::Balanced,
        _ => Preset::Background,
    }
}

fn cpu_load() -> (u64, u8) {
    orbist_trace::skip!("Transient load averages for host recommendations");
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
    let cpu_millicores = fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| {
            let load = s.split_whitespace().next()?;
            let (whole, part) = load.split_once('.')?;
            let whole = whole.parse::<u64>().ok()?;
            let fraction = format!("{part:0<3}").get(..3)?.parse::<u64>().ok()?;
            whole.checked_mul(1000)?.checked_add(fraction)
        })
        .unwrap_or_default();
    (
        cpu_millicores,
        u8::try_from((cpu_millicores / (cores * 10)).min(100)).unwrap_or(100),
    )
}

fn sample() -> (Telemetry, u8) {
    orbist_trace::skip!("Transient host pressure is sampled at admission and never logged");
    let os = if cfg!(windows) {
        TargetOs::Windows
    } else if cfg!(target_os = "macos") {
        TargetOs::MacOs
    } else {
        TargetOs::Linux
    };
    let reading = health::host::read_pressure(os, &System).ok();
    let (cpu_millicores, percent) = cpu_load();
    let ram_mib = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| {
            let total = s
                .lines()
                .find_map(|line| line.strip_prefix("MemTotal:"))?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()?;
            Some((total / 1024).saturating_sub(reading?.free_mib))
        })
        .unwrap_or_default();
    (
        Telemetry {
            used: Resources {
                cpu_millicores,
                ram_mib,
                ..Resources::default()
            },
            battery_percent: reading.and_then(|r| r.battery_percent),
            celsius: reading.map_or(0, |r| r.celsius),
            on_battery: false,
        },
        percent,
    )
}

fn suggested(policy: &Policy, recommended: Preset) -> Preset {
    orbist_trace::skip!("Enrollment defaults are computed without changing user overrides");
    match policy.enrollment {
        Some(Enrollment::Revoked | Enrollment::Paired(Profile::Restricted)) => Preset::Paused,
        Some(Enrollment::Paired(Profile::Worker)) => Preset::Dedicated,
        _ => recommended,
    }
}

fn effective(policy: &Policy, recommended: Preset) -> Capacity {
    orbist_trace::skip!("Pure profile and manual override precedence");
    let mut capacity = policy.capacity.clone();
    let default = suggested(policy, recommended);
    capacity.preset = if default == Preset::Paused {
        default
    } else {
        policy.chosen.unwrap_or(default)
    };
    capacity
}

fn validate(cap: &Capacity) -> Result<(), String> {
    orbist_trace::skip!("Validate machine limits before installing any setting");
    if cap.min_battery_percent > 100
        || !(1..=125).contains(&cap.max_celsius) && cap.max_celsius != u8::MAX
        || cap.hours.is_some_and(|(a, b)| a >= 24 || b > 24 || a == b)
        || cap.caps.values().any(|v| *v == 0 || *v > 1_000_000_000)
    {
        return Err("Invalid resource limit or UTC hours".into());
    }
    Ok(())
}

fn text(e: impl std::fmt::Display) -> String {
    orbist_trace::skip!("Format local machine policy errors");
    e.to_string()
}

fn read(
    journal: &Journal<'_>,
    node: &orbist_protocol::NodeKey,
    name: &str,
) -> Result<(Policy, Preset), String> {
    orbist_trace::skip!("Read the installed revision and measured recommendation");
    let key = format!("machine/{}", node.0);
    let current =
        crate::journal::get::<Applied>(journal.0, &format!("applied/{key}")).map_err(text)?;
    let policy = if let Some(saved) = current {
        serde_json::from_str::<Policy>(&saved.value).map_err(text)?
    } else {
        let capacity = execution::capacity(journal, name).map_err(text)?;
        Policy {
            chosen: (capacity.preset != Preset::Dedicated).then_some(capacity.preset),
            capacity,
            ..Policy::default()
        }
    };
    let load = if node == &journal.0.identity().node_key {
        cpu_load().1
    } else {
        let telemetry = execution::telemetry(journal, node).map_err(text)?;
        u8::try_from((telemetry.used.cpu_millicores / 10).min(100)).unwrap_or(100)
    };
    let recommended = recommend(load);
    Ok((policy, recommended))
}

pub fn view(
    home: &mut Coordinator,
    worker: Option<&orbist_protocol::fleet::Worker>,
) -> Result<(Policy, Preset), String> {
    orbist_trace::skip!("Read-only Devices projection on the local desktop mirror");
    let (node, name) = worker.map_or_else(
        || {
            (
                home.identity().node_key.clone(),
                home.identity().device_name.clone(),
            )
        },
        |w| (w.id.clone(), w.name.clone()),
    );
    let (mut policy, recommended) = read(&Journal(home), &node, &name)?;
    let default = suggested(&policy, recommended);
    policy.capacity = effective(&policy, recommended);
    Ok((policy, default))
}

pub fn configure(
    home: &mut Coordinator,
    data: &Path,
    target: Option<&str>,
    update: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    orbist_trace::event!("machine.configure", "write": update.is_some());
    let (node, name) = if let Some(target) = target {
        let node = fleet::resolve_member(home, target).ok_or("Unknown computer")?;
        let name = home
            .member_name(&node)
            .ok_or("Unknown computer")?
            .to_owned();
        (node, name)
    } else {
        (
            home.identity().node_key.clone(),
            home.identity().device_name.clone(),
        )
    };
    let key = format!("machine/{}", node.0);
    let mut journal = Journal(home);
    let (mut policy, recommended) = read(&journal, &node, &name).map_err(text)?;
    if let Some(value) = update {
        let mut next: Policy = serde_json::from_value(value).map_err(text)?;
        validate(&next.capacity)?;
        if next.revision != policy.revision {
            return Err("Settings changed. Refresh Devices.".into());
        }
        next.revision = next.revision.checked_add(1).ok_or("Revision overflow")?;
        let wanted = Applied {
            name: key,
            revision: next.revision,
            value: serde_json::to_string(&next).map_err(text)?,
        };
        let mut installer = FileSetting(data.join(format!(
            "machine-{}.json",
            orbist_fleet::checkpoint::hex(&Sha256::digest(node.0.as_bytes()))
        )));
        apply_setting(&mut journal, &mut installer, &wanted).map_err(text)?;
        if !applied_settings(&journal).map_err(text)?.contains(&wanted) {
            return Err("Cannot verify applied policy".into());
        }
        execution::set_capacity(&mut journal, &name, &effective(&next, recommended))
            .map_err(text)?;
        policy = next;
    }
    let suggested = suggested(&policy, recommended);
    policy.capacity = effective(&policy, recommended);
    serde_json::to_value((policy, suggested)).map_err(text)
}

fn reason(
    cap: &Capacity,
    reading: &Telemetry,
    demand: &execution::Demand,
    hour: u8,
) -> Option<&'static str> {
    orbist_trace::skip!("Pure final launch check using the same budgets as routing");
    let dimension = |g: Gauge| Dimension {
        used: g.of(&reading.used),
        total: u64::MAX,
        cap: cap.caps.get(&g).copied(),
    };
    let measured = Reading {
        preset: cap.preset,
        cpu: dimension(Gauge::Cpu),
        ram: dimension(Gauge::Ram),
        disk: dimension(Gauge::Disk),
        network: dimension(Gauge::Network),
        gpu: dimension(Gauge::Gpu),
        battery_percent: reading.battery_percent,
        celsius: reading.celsius,
        hour,
    };
    let limits = Limits {
        min_battery_percent: cap.min_battery_percent,
        max_celsius: cap.max_celsius,
        hours: cap.hours,
    };
    let mut resources = demand.resources;
    resources.cpu_millicores = resources.cpu_millicores.max(1);
    resources.ram_mib = resources.ram_mib.max(1);
    admission(&measured, &limits)
        .check(resources, demand.priority)
        .err()
        .map(execution::held)
}

fn utc_hour() -> u8 {
    orbist_trace::skip!("Current UTC hour for admission windows");
    u8::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            / 3600
            % 24,
    )
    .unwrap_or_default()
}

pub(super) fn worker_blocked(
    home: &mut Coordinator,
    worker: &orbist_protocol::fleet::Worker,
    task: &str,
) -> Result<Option<&'static str>, ReplicaError> {
    orbist_trace::skip!("Placement records the worker capacity blocker");
    let journal = Journal(home);
    let reading = execution::telemetry(&journal, &worker.id)?;
    let key = format!("applied/machine/{}", worker.id.0);
    let cap = if let Some(saved) = crate::journal::get::<Applied>(journal.0, &key)? {
        let load = u8::try_from((reading.used.cpu_millicores / 10).min(100)).unwrap_or(100);
        effective(&serde_json::from_str(&saved.value)?, recommend(load))
    } else {
        execution::capacity(&journal, &worker.name)?
    };
    Ok(reason(
        &cap,
        &reading,
        &execution::demand(&journal, task)?,
        utc_hour(),
    ))
}

pub fn blocked(home: &mut Coordinator, task: &str) -> Result<Option<&'static str>, ReplicaError> {
    orbist_trace::skip!("Repeated queue and authorization checks, holds recorded by the caller");
    let name = home.identity().device_name.clone();
    let key = format!("applied/machine/{}", home.identity().node_key.0);
    let saved = crate::journal::get::<Applied>(home, &key)?;
    let journal = Journal(home);
    let (reading, load) = sample();
    let cap = if let Some(saved) = saved {
        effective(&serde_json::from_str(&saved.value)?, recommend(load))
    } else {
        execution::capacity(&journal, &name)?
    };
    let hour = utc_hour();
    Ok(reason(
        &cap,
        &reading,
        &execution::demand(&journal, task)?,
        hour,
    ))
}

impl Policy {
    #[must_use]
    pub fn limits(&self) -> [(&'static str, Option<String>); 8] {
        orbist_trace::skip!("Read-only resource labels and installed override values");
        let cap = &self.capacity;
        let gauge = |g| cap.caps.get(&g).map(u64::to_string);
        [
            ("CPU (millicores)", gauge(Gauge::Cpu)),
            ("RAM (MiB)", gauge(Gauge::Ram)),
            ("Disk (MiB)", gauge(Gauge::Disk)),
            ("Network (kbps)", gauge(Gauge::Network)),
            ("GPU (milli-devices)", gauge(Gauge::Gpu)),
            (
                "Minimum battery (%)",
                (cap.min_battery_percent != 0).then(|| cap.min_battery_percent.to_string()),
            ),
            (
                "Maximum temperature (°C)",
                (cap.max_celsius != u8::MAX).then(|| cap.max_celsius.to_string()),
            ),
            (
                "Hours (UTC, 0-24)",
                cap.hours.map(|(a, b)| format!("{a}-{b}")),
            ),
        ]
    }

    pub fn edit(&mut self, key: &str, value: &str) -> Result<(), String> {
        orbist_trace::skip!("Parse a single Devices field before service validation");
        let reset = value.is_empty();
        if key == "Preset" {
            self.chosen = match value {
                "" => None,
                "Dedicated" => Some(Preset::Dedicated),
                "Balanced" => Some(Preset::Balanced),
                "Background" => Some(Preset::Background),
                "Paused" => Some(Preset::Paused),
                _ => return Err("Unknown workload".into()),
            };
            return Ok(());
        }
        let index = self
            .limits()
            .iter()
            .position(|(name, _)| *name == key)
            .ok_or("Unknown resource")?;
        let cap = &mut self.capacity;
        match index {
            5 => {
                cap.min_battery_percent = if reset {
                    0
                } else {
                    value.parse().map_err(text)?
                };
            }
            6 => {
                cap.max_celsius = if reset {
                    u8::MAX
                } else {
                    value.parse().map_err(text)?
                };
            }
            7 => {
                cap.hours = if reset {
                    None
                } else {
                    let (from, to) = value.split_once('-').ok_or("Enter UTC hours, e.g. 9-17")?;
                    Some((from.parse().map_err(text)?, to.parse().map_err(text)?))
                };
            }
            _ => {
                let gauge = Gauge::ALL[index];
                if reset {
                    cap.caps.remove(&gauge);
                } else {
                    cap.caps.insert(gauge, value.parse().map_err(text)?);
                }
            }
        }
        validate(cap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_limits_and_recovery() {
        let mut policy = Policy::default();
        let mut reading = Telemetry::default();
        let mut demand = execution::Demand::default();
        demand.resources.cpu_millicores = 500;
        demand.resources.ram_mib = 1024;
        for (key, value, hold) in [
            ("CPU (millicores)", "499", "cpu limit"),
            ("RAM (MiB)", "1023", "ram limit"),
        ] {
            assert!(policy.edit(key, value).is_ok());
            assert_eq!(reason(&policy.capacity, &reading, &demand, 9), Some(hold));
            assert!(policy.edit(key, "").is_ok());
        }
        assert!(policy.edit("Minimum battery (%)", "101").is_err());
        assert!(policy.edit("Minimum battery (%)", "25").is_ok());
        assert!(policy.edit("Maximum temperature (°C)", "80").is_ok());
        assert!(policy.edit("Hours (UTC, 0-24)", "22-6").is_ok());
        reading.battery_percent = Some(24);
        assert_eq!(
            reason(&policy.capacity, &reading, &demand, 22),
            Some("battery")
        );
        reading.battery_percent = Some(25);
        reading.celsius = 81;
        assert_eq!(
            reason(&policy.capacity, &reading, &demand, 22),
            Some("thermal")
        );
        reading.celsius = 80;
        assert_eq!(
            reason(&policy.capacity, &reading, &demand, 6),
            Some("outside schedule")
        );
        assert_eq!(reason(&policy.capacity, &reading, &demand, 2), None);
    }

    #[test]
    fn enrollment_respects_grants_and_holds_unsafe_drivers() {
        let mut policy = Policy {
            enrollment: Some(Enrollment::Paired(Profile::Personal)),
            ..Policy::default()
        };
        assert_eq!(
            effective(&policy, Preset::Background).preset,
            Preset::Background
        );
        policy.enrollment = Some(Enrollment::Paired(Profile::Worker));
        assert_eq!(
            effective(&policy, Preset::Background).preset,
            Preset::Dedicated
        );
        policy.chosen = Some(Preset::Balanced);
        assert_eq!(
            effective(&policy, Preset::Background).preset,
            Preset::Balanced
        );
        for state in [Enrollment::Paired(Profile::Restricted), Enrollment::Revoked] {
            policy.enrollment = Some(state);
            assert_eq!(effective(&policy, Preset::Dedicated).preset, Preset::Paused);
        }
    }

    #[test]
    fn load_changes_recommendation_but_preserves_override() {
        let mut policy = Policy::default();
        assert_eq!(effective(&policy, recommend(5)).preset, Preset::Dedicated);
        assert_eq!(effective(&policy, recommend(90)).preset, Preset::Background);
        policy.chosen = Some(Preset::Balanced);
        assert_eq!(effective(&policy, recommend(90)).preset, Preset::Balanced);
    }
}
