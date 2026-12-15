use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use super::{
    InventoryError, MachineAdapter, NativeMachine, Platform, RawChange, RawPackage, RawResources,
    Scope,
};

pub trait HostSource {
    fn file(&self, path: &str) -> Option<String>;
    fn command(&self, program: &str, args: &[&str]) -> Result<String, String>;
}

impl<T: HostSource + ?Sized> HostSource for &T {
    fn file(&self, path: &str) -> Option<String> {
        (**self).file(path)
    }

    fn command(&self, program: &str, args: &[&str]) -> Result<String, String> {
        (**self).command(program, args)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct System;

impl HostSource for System {
    fn file(&self, path: &str) -> Option<String> {
        fs::read_to_string(path).ok()
    }

    fn command(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|err| err.to_string())?;
        if !output.status.success() {
            return Err(format!("{program} exited with {}", output.status));
        }
        String::from_utf8(output.stdout).map_err(|err| err.to_string())
    }
}

pub trait Probe {
    fn platform(&self) -> Platform;
    fn packages(&self, source: &dyn HostSource) -> Result<Vec<RawPackage>, InventoryError>;
    fn resources(&self, source: &dyn HostSource) -> Result<RawResources, InventoryError>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Linux;
#[derive(Debug, Clone, Copy, Default)]
pub struct MacOs;
#[derive(Debug, Clone, Copy, Default)]
pub struct Windows;

pub struct Host<P, S> {
    probe: P,
    source: S,
    seen_packages: Option<Vec<RawPackage>>,
    seen_resources: Option<RawResources>,
}

impl<P: Probe, S: HostSource> Host<P, S> {
    pub fn new(probe: P, source: S) -> Self {
        Self {
            probe,
            source,
            seen_packages: None,
            seen_resources: None,
        }
    }
}

impl<P: Probe, S: HostSource> MachineAdapter for Host<P, S> {
    fn platform(&self) -> Platform {
        self.probe.platform()
    }

    fn read_variables(&mut self) -> Result<BTreeMap<String, String>, InventoryError> {
        Ok(BTreeMap::new())
    }

    fn read_dotfiles(&mut self) -> Result<BTreeMap<String, String>, InventoryError> {
        Ok(BTreeMap::new())
    }

    fn read_packages(&mut self) -> Result<Vec<RawPackage>, InventoryError> {
        let packages = self.probe.packages(&self.source)?;
        self.seen_packages = Some(packages.clone());
        Ok(packages)
    }

    fn read_resources(&mut self) -> Result<RawResources, InventoryError> {
        let resources = self.probe.resources(&self.source)?;
        self.seen_resources = Some(resources.clone());
        Ok(resources)
    }

    fn poll_changes(&mut self, scopes: &BTreeSet<Scope>) -> Result<Vec<RawChange>, InventoryError> {
        let mut changes = Vec::new();
        if scopes.contains(&Scope::Packages) {
            let packages = self.probe.packages(&self.source)?;
            if let Some(before) = &self.seen_packages {
                package_changes(before, &packages, &mut changes);
            }
            self.seen_packages = Some(packages);
        }
        if scopes.contains(&Scope::Resources) {
            let resources = self.probe.resources(&self.source)?;
            if let Some(before) = &self.seen_resources
                && before != &resources
            {
                changes.push(RawChange::ResourcesUpdated(resources.clone()));
            }
            self.seen_resources = Some(resources);
        }
        Ok(changes)
    }
}

fn package_changes(before: &[RawPackage], after: &[RawPackage], out: &mut Vec<RawChange>) {
    let key = |p: &RawPackage| (p.manager.clone(), p.name.clone());
    let old: BTreeMap<_, _> = before.iter().map(|p| (key(p), p)).collect();
    let new: BTreeMap<_, _> = after.iter().map(|p| (key(p), p)).collect();
    for (k, package) in &new {
        if old
            .get(k)
            .is_none_or(|prior| prior.version != package.version)
        {
            out.push(RawChange::PackageUpdated((*package).clone()));
        }
    }
    for (manager, name) in old.keys().filter(|k| !new.contains_key(*k)) {
        out.push(RawChange::PackageRemoved {
            manager: manager.clone(),
            name: name.clone(),
        });
    }
}

pub struct HostMachine {
    home: PathBuf,
    system: Box<dyn MachineAdapter + Send>,
}

impl HostMachine {
    #[must_use]
    pub fn new(home: PathBuf, system: Box<dyn MachineAdapter + Send>) -> Self {
        Self { home, system }
    }

    #[must_use]
    pub fn current(home: PathBuf) -> Self {
        let system: Box<dyn MachineAdapter + Send> = if cfg!(windows) {
            Box::new(Host::new(Windows, System))
        } else if cfg!(target_os = "macos") {
            Box::new(Host::new(MacOs, System))
        } else {
            Box::new(Host::new(Linux, System))
        };
        Self::new(home, system)
    }
}

impl MachineAdapter for HostMachine {
    fn platform(&self) -> Platform {
        self.system.platform()
    }

    fn read_variables(&mut self) -> Result<BTreeMap<String, String>, InventoryError> {
        NativeMachine::new(&self.home, &mut *self.system).read_variables()
    }

    fn read_dotfiles(&mut self) -> Result<BTreeMap<String, String>, InventoryError> {
        NativeMachine::new(&self.home, &mut *self.system).read_dotfiles()
    }

    fn read_packages(&mut self) -> Result<Vec<RawPackage>, InventoryError> {
        NativeMachine::new(&self.home, &mut *self.system).read_packages()
    }

    fn read_resources(&mut self) -> Result<RawResources, InventoryError> {
        NativeMachine::new(&self.home, &mut *self.system).read_resources()
    }

    fn poll_changes(&mut self, scopes: &BTreeSet<Scope>) -> Result<Vec<RawChange>, InventoryError> {
        NativeMachine::new(&self.home, &mut *self.system).poll_changes(scopes)
    }
}

fn io(message: impl Into<String>) -> InventoryError {
    InventoryError::Io(message.into())
}

fn package(manager: &str, name: &str, version: &str) -> RawPackage {
    RawPackage {
        manager: manager.to_owned(),
        name: name.to_owned(),
        version: version.to_owned(),
    }
}

#[must_use]
pub fn parse_dpkg(text: &str) -> Vec<RawPackage> {
    text.split("\n\n")
        .filter_map(|stanza| {
            let field = |key: &str| {
                stanza
                    .lines()
                    .find_map(|line| line.strip_prefix(key)?.strip_prefix(": "))
                    .map(str::trim)
            };
            let installed = field("Status")?.split_whitespace().last() == Some("installed");
            installed.then_some(())?;
            Some(package("dpkg", field("Package")?, field("Version")?))
        })
        .collect()
}

#[must_use]
pub fn parse_apk(text: &str) -> Vec<RawPackage> {
    text.split("\n\n")
        .filter_map(|stanza| {
            let field = |key: &str| {
                stanza
                    .lines()
                    .find_map(|line| line.strip_prefix(key))
                    .map(str::trim)
            };
            Some(package("apk", field("P:")?, field("V:")?))
        })
        .collect()
}

#[must_use]
pub fn parse_rpm(text: &str) -> Vec<RawPackage> {
    text.lines()
        .filter_map(|line| {
            let (name, version) = line.split_once('\t')?;
            Some(package("rpm", name.trim(), version.trim()))
        })
        .collect()
}

#[must_use]
pub fn parse_meminfo_mb(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib / 1024)
}

#[must_use]
pub fn parse_cpuinfo_cores(text: &str) -> u32 {
    let count = text
        .lines()
        .filter(|l| l.split(':').next().is_some_and(|k| k.trim() == "processor"))
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[must_use]
pub fn parse_df_free_mb(text: &str) -> Option<u64> {
    let line = text.lines().nth(1)?;
    let kib: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(kib / 1024)
}

pub fn parse_profiler_applications(text: &str) -> Result<Vec<RawPackage>, InventoryError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| io(e.to_string()))?;
    let apps = value
        .get("SPApplicationsDataType")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| io("applications missing"))?;
    Ok(apps
        .iter()
        .filter_map(|app| {
            let name = app.get("_name")?.as_str()?;
            let version = app.get("version")?.as_str()?;
            Some(package("applications", name, version))
        })
        .collect())
}

pub fn parse_profiler_hardware(text: &str) -> Result<(u32, u64), InventoryError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| io(e.to_string()))?;
    let hardware = value
        .get("SPHardwareDataType")
        .and_then(|v| v.get(0))
        .ok_or_else(|| io("hardware missing"))?;
    let cores = hardware
        .get("number_processors")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| s.trim_start_matches("proc ").split(':').next())
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| io("processor count missing"))?;
    let memory = hardware
        .get("physical_memory")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| io("memory missing"))?;
    let mut parts = memory.split_whitespace();
    let amount: u64 = parts
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| io("memory missing"))?;
    let unit = match parts.next() {
        Some("TB") => 1024 * 1024,
        Some("GB") => 1024,
        Some("MB") => 1,
        _ => return Err(io("memory unit unknown")),
    };
    Ok((cores, amount * unit))
}

#[must_use]
pub fn parse_registry_uninstall(text: &str) -> Vec<RawPackage> {
    let mut packages = Vec::new();
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut flush = |name: &mut Option<String>, version: &mut Option<String>| {
        if let (Some(n), Some(v)) = (name.take(), version.take()) {
            packages.push(package("registry", &n, &v));
        }
        *name = None;
        *version = None;
    };
    for line in text.lines() {
        if line.starts_with("HKEY_") {
            flush(&mut name, &mut version);
        } else if let Some((key, value)) = registry_value(line) {
            match key {
                "DisplayName" => name = Some(value.to_owned()),
                "DisplayVersion" => version = Some(value.to_owned()),
                _ => {}
            }
        }
    }
    flush(&mut name, &mut version);
    packages
}

fn registry_value(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    let (key, rest) = trimmed.split_once("    ")?;
    let (kind, value) = rest.trim_start().split_once("    ")?;
    kind.starts_with("REG_")
        .then_some((key.trim(), value.trim()))
}

#[must_use]
pub fn parse_windows_resources(text: &str) -> Option<(u32, u64, u64)> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let memory: u64 = lines.next()?.parse().ok()?;
    let cores: u32 = lines.next()?.parse().ok()?;
    let free: u64 = lines.next()?.parse().ok()?;
    Some((cores, memory / (1024 * 1024), free / (1024 * 1024)))
}

fn home_path() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/".to_owned())
}

impl Probe for Linux {
    fn platform(&self) -> Platform {
        Platform::Linux
    }

    fn packages(&self, source: &dyn HostSource) -> Result<Vec<RawPackage>, InventoryError> {
        let mut packages = Vec::new();
        let mut found = false;
        if let Some(text) = source.file("/var/lib/dpkg/status") {
            found = true;
            packages.extend(parse_dpkg(&text));
        }
        if let Some(text) = source.file("/lib/apk/db/installed") {
            found = true;
            packages.extend(parse_apk(&text));
        }
        if let Ok(text) = source.command(
            "rpm",
            &["-qa", "--qf", "%{NAME}\\t%{VERSION}-%{RELEASE}\\n"],
        ) {
            found = true;
            packages.extend(parse_rpm(&text));
        }
        if found {
            Ok(packages)
        } else {
            Err(io("no supported package database"))
        }
    }

    fn resources(&self, source: &dyn HostSource) -> Result<RawResources, InventoryError> {
        let memory = source
            .file("/proc/meminfo")
            .and_then(|t| parse_meminfo_mb(&t))
            .ok_or_else(|| io("memory unavailable"))?;
        let cores = source
            .file("/proc/cpuinfo")
            .map(|t| parse_cpuinfo_cores(&t))
            .filter(|n| *n > 0)
            .ok_or_else(|| io("processors unavailable"))?;
        let disk = source
            .command("df", &["-Pk", &home_path()])
            .ok()
            .and_then(|t| parse_df_free_mb(&t))
            .ok_or_else(|| io("disk unavailable"))?;
        Ok(RawResources {
            os: "linux".into(),
            arch: std::env::consts::ARCH.into(),
            cpu_cores: cores,
            memory_mb: memory,
            disk_free_mb: disk,
        })
    }
}

impl Probe for MacOs {
    fn platform(&self) -> Platform {
        Platform::MacOs
    }

    fn packages(&self, source: &dyn HostSource) -> Result<Vec<RawPackage>, InventoryError> {
        let text = source
            .command("system_profiler", &["-json", "SPApplicationsDataType"])
            .map_err(io)?;
        parse_profiler_applications(&text)
    }

    fn resources(&self, source: &dyn HostSource) -> Result<RawResources, InventoryError> {
        let text = source
            .command("system_profiler", &["-json", "SPHardwareDataType"])
            .map_err(io)?;
        let (cores, memory) = parse_profiler_hardware(&text)?;
        let disk = source
            .command("df", &["-Pk", &home_path()])
            .ok()
            .and_then(|t| parse_df_free_mb(&t))
            .ok_or_else(|| io("disk unavailable"))?;
        Ok(RawResources {
            os: "macos".into(),
            arch: std::env::consts::ARCH.into(),
            cpu_cores: cores,
            memory_mb: memory,
            disk_free_mb: disk,
        })
    }
}

const UNINSTALL: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall";
const WINDOWS_RESOURCES: &str = "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory; [Environment]::ProcessorCount; (Get-PSDrive -Name C).Free";

impl Probe for Windows {
    fn platform(&self) -> Platform {
        Platform::Windows
    }

    fn packages(&self, source: &dyn HostSource) -> Result<Vec<RawPackage>, InventoryError> {
        let text = source
            .command("reg", &["query", UNINSTALL, "/s"])
            .map_err(io)?;
        Ok(parse_registry_uninstall(&text))
    }

    fn resources(&self, source: &dyn HostSource) -> Result<RawResources, InventoryError> {
        let text = source
            .command("powershell", &["-NoProfile", "-Command", WINDOWS_RESOURCES])
            .map_err(io)?;
        let (cores, memory, disk) =
            parse_windows_resources(&text).ok_or_else(|| io("resources unavailable"))?;
        Ok(RawResources {
            os: "windows".into(),
            arch: std::env::consts::ARCH.into(),
            cpu_cores: cores,
            memory_mb: memory,
            disk_free_mb: disk,
        })
    }
}

#[must_use]
pub fn home_directory() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| Path::new(p).is_absolute())
}
