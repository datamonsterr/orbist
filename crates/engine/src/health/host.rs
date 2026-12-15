use std::{
    fs,
    path::{Path, PathBuf},
};

use orbist_routing::Pressure;

use super::{CacheEntry, CacheStore, Skip};
use crate::{inventory::host::HostSource, setup::TargetOs};

pub const MIN_BATTERY: u8 = 20;
pub const MAX_CELSIUS: u8 = 85;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub free_mib: u64,
    pub battery_percent: Option<u8>,
    pub celsius: u8,
}

#[must_use]
pub fn parse_available_mib(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find(|l| l.starts_with("MemAvailable:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib / 1024)
}

#[must_use]
pub fn parse_millidegrees(text: &str) -> Option<u8> {
    let milli: u32 = text.trim().parse().ok()?;
    u8::try_from(milli / 1000).ok()
}

#[must_use]
pub fn parse_percent(text: &str) -> Option<u8> {
    let digits: String = text
        .trim()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok().filter(|p| *p <= 100)
}

#[must_use]
pub fn parse_vm_stat_mib(text: &str) -> Option<u64> {
    let first = text.lines().next()?;
    let size: u64 = first
        .split("page size of ")
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let pages = |label: &str| -> Option<u64> {
        text.lines()
            .find(|l| l.starts_with(label))?
            .split(':')
            .nth(1)?
            .trim()
            .trim_end_matches('.')
            .parse()
            .ok()
    };
    let free = pages("Pages free")?.checked_add(pages("Pages inactive")?)?;
    Some(free.checked_mul(size)? / (1024 * 1024))
}

#[must_use]
pub fn parse_pmset_battery(text: &str) -> Option<u8> {
    let at = text.find('%')?;
    let digits: String = text[..at]
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse().ok().filter(|p| *p <= 100)
}

#[must_use]
pub fn parse_windows_pressure(text: &str) -> Option<(u64, Option<u8>)> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let free_kib: u64 = lines.next()?.parse().ok()?;
    let battery = lines.next().and_then(parse_percent);
    Some((free_kib / 1024, battery))
}

const WINDOWS_PRESSURE: &str = "(Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory; (Get-CimInstance Win32_Battery | Select-Object -First 1).EstimatedChargeRemaining";

pub fn read_pressure(os: TargetOs, source: &dyn HostSource) -> Result<Reading, String> {
    match os {
        TargetOs::Linux => {
            let free_mib = source
                .file("/proc/meminfo")
                .and_then(|t| parse_available_mib(&t))
                .ok_or("memory unavailable")?;
            let battery_percent = source
                .file("/sys/class/power_supply/BAT0/capacity")
                .and_then(|t| parse_percent(&t));
            let celsius = source
                .file("/sys/class/thermal/thermal_zone0/temp")
                .and_then(|t| parse_millidegrees(&t))
                .unwrap_or(0);
            Ok(Reading {
                free_mib,
                battery_percent,
                celsius,
            })
        }
        TargetOs::MacOs => {
            let free_mib =
                parse_vm_stat_mib(&source.command("vm_stat", &[])?).ok_or("memory unavailable")?;
            let battery_percent = source
                .command("pmset", &["-g", "batt"])
                .ok()
                .and_then(|t| parse_pmset_battery(&t));
            Ok(Reading {
                free_mib,
                battery_percent,
                celsius: 0,
            })
        }
        TargetOs::Windows => {
            let text =
                source.command("powershell", &["-NoProfile", "-Command", WINDOWS_PRESSURE])?;
            let (free_mib, battery_percent) =
                parse_windows_pressure(&text).ok_or("memory unavailable")?;
            Ok(Reading {
                free_mib,
                battery_percent,
                celsius: 0,
            })
        }
    }
}

#[must_use]
pub fn pressure(reading: Reading, cores: u32, agents: u32, builds: u32) -> Pressure {
    Pressure {
        free_mib: reading.free_mib,
        agent_limit: cores.max(1),
        build_limit: (cores / 2).max(1),
        agents,
        builds,
        battery_percent: reading.battery_percent,
        min_battery: MIN_BATTERY,
        celsius: reading.celsius,
        max_celsius: MAX_CELSIUS,
    }
}

pub struct DirCache {
    root: PathBuf,
}

impl DirCache {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    #[must_use]
    pub fn ids(&self) -> Vec<u64> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut ids: Vec<u64> = entries
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect();
        ids.sort_unstable();
        ids
    }

    fn path(&self, id: u64) -> PathBuf {
        self.root.join(id.to_string())
    }
}

fn size(path: &Path) -> std::io::Result<u64> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Ok(meta.len());
    }
    let mut total = 0u64;
    for entry in fs::read_dir(path)? {
        total = total.saturating_add(size(&entry?.path())?);
    }
    Ok(total)
}

impl CacheStore for DirCache {
    fn with_exclusive(&mut self, id: u64, allow: fn(&CacheEntry) -> bool) -> Result<u64, Skip> {
        let path = self.path(id);
        let meta = fs::symlink_metadata(&path).map_err(|_| Skip::Missing)?;
        let root = self.root.canonicalize().map_err(|_| Skip::Failed)?;
        let contained = path
            .canonicalize()
            .is_ok_and(|real| real.starts_with(&root) && real != root);
        let building = path.join(".building").exists();
        let entry = CacheEntry {
            owned: path.join(".orbist-cache").is_file(),
            contained,
            link: meta.file_type().is_symlink(),
            building,
            rebuildable: path.join(".rebuildable").is_file(),
            bytes: size(&path).map_err(|_| Skip::Failed)?,
        };
        if entry.building {
            return Err(Skip::Leased);
        }
        if !allow(&entry) {
            return Err(Skip::Unsafe);
        }
        fs::remove_dir_all(&path).map_err(|_| Skip::Failed)?;
        Ok(entry.bytes)
    }
}
