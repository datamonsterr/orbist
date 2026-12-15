use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::sanitize::{
    OmittedEntry, VaultCatalog, sanitize_dotfile, sanitize_package, sanitize_resources,
    sanitize_variable,
};
use super::{
    DeviceId, InventoryDelta, InventoryError, ItemId, Platform, SanitizedValue, ScanConsent,
    ScanMode, Scope,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawPackage {
    pub manager: String,
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawResources {
    pub os: String,
    pub arch: String,
    pub cpu_cores: u32,
    pub memory_mb: u64,
    pub disk_free_mb: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawChange {
    VariableUpdated { name: String, value: String },
    VariableRemoved { name: String },
    DotfileUpdated { path: String, content: String },
    DotfileRemoved { path: String },
    PackageUpdated(RawPackage),
    PackageRemoved { manager: String, name: String },
    ResourcesUpdated(RawResources),
}

pub trait MachineAdapter {
    fn platform(&self) -> Platform;
    fn read_variables(&mut self) -> Result<BTreeMap<String, String>, InventoryError>;
    fn read_dotfiles(&mut self) -> Result<BTreeMap<String, String>, InventoryError>;
    fn read_packages(&mut self) -> Result<Vec<RawPackage>, InventoryError>;
    fn read_resources(&mut self) -> Result<RawResources, InventoryError>;
    fn poll_changes(&mut self) -> Result<Vec<RawChange>, InventoryError>;
}

#[derive(Debug, Clone)]
pub struct SimulatedAdapter {
    platform: Platform,
    variables: BTreeMap<String, String>,
    dotfiles: BTreeMap<String, String>,
    packages: Vec<RawPackage>,
    resources: RawResources,
    pending_changes: Vec<RawChange>,
    variable_reads: usize,
    dotfile_reads: usize,
    package_reads: usize,
    resource_reads: usize,
    change_polls: usize,
}

impl SimulatedAdapter {
    #[must_use]
    pub fn new(
        platform: Platform,
        variables: BTreeMap<String, String>,
        dotfiles: BTreeMap<String, String>,
        packages: Vec<RawPackage>,
        resources: RawResources,
    ) -> Self {
        Self {
            platform,
            variables,
            dotfiles,
            packages,
            resources,
            pending_changes: Vec::new(),
            variable_reads: 0,
            dotfile_reads: 0,
            package_reads: 0,
            resource_reads: 0,
            change_polls: 0,
        }
    }

    pub fn set_package(&mut self, package: RawPackage) {
        if let Some(existing) = self
            .packages
            .iter_mut()
            .find(|item| item.manager == package.manager && item.name == package.name)
        {
            existing.version.clone_from(&package.version);
        } else {
            self.packages.push(package.clone());
        }
        self.pending_changes.push(RawChange::PackageUpdated(package));
    }

    pub fn set_dotfile(&mut self, path: String, content: String) {
        self.dotfiles.insert(path.clone(), content.clone());
        self.pending_changes
            .push(RawChange::DotfileUpdated { path, content });
    }

    pub fn queue_change(&mut self, change: RawChange) {
        self.pending_changes.push(change);
    }

    #[must_use]
    pub fn variable_reads(&self) -> usize {
        self.variable_reads
    }

    #[must_use]
    pub fn dotfile_reads(&self) -> usize {
        self.dotfile_reads
    }

    #[must_use]
    pub fn package_reads(&self) -> usize {
        self.package_reads
    }

    #[must_use]
    pub fn resource_reads(&self) -> usize {
        self.resource_reads
    }

    #[must_use]
    pub fn total_reads(&self) -> usize {
        self.variable_reads
            + self.dotfile_reads
            + self.package_reads
            + self.resource_reads
            + self.change_polls
    }
}

impl MachineAdapter for SimulatedAdapter {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn read_variables(&mut self) -> Result<BTreeMap<String, String>, InventoryError> {
        self.variable_reads = self.variable_reads.saturating_add(1);
        Ok(self.variables.clone())
    }

    fn read_dotfiles(&mut self) -> Result<BTreeMap<String, String>, InventoryError> {
        self.dotfile_reads = self.dotfile_reads.saturating_add(1);
        Ok(self.dotfiles.clone())
    }

    fn read_packages(&mut self) -> Result<Vec<RawPackage>, InventoryError> {
        self.package_reads = self.package_reads.saturating_add(1);
        Ok(self.packages.clone())
    }

    fn read_resources(&mut self) -> Result<RawResources, InventoryError> {
        self.resource_reads = self.resource_reads.saturating_add(1);
        Ok(self.resources.clone())
    }

    fn poll_changes(&mut self) -> Result<Vec<RawChange>, InventoryError> {
        self.change_polls = self.change_polls.saturating_add(1);
        Ok(std::mem::take(&mut self.pending_changes))
    }
}

#[derive(Debug, Clone)]
enum PendingObservation {
    Upsert(ItemId, SanitizedValue),
    Remove(ItemId),
    Omit(OmittedEntry),
}

#[derive(Debug, Clone)]
pub struct MachineScanner {
    device: DeviceId,
    consent: Option<ScanConsent>,
    vault: VaultCatalog,
    watching: bool,
    last_platform: Option<Platform>,
    pending_batch: Vec<PendingObservation>,
}

impl MachineScanner {
    #[must_use]
    pub fn new(device: DeviceId, vault: VaultCatalog) -> Self {
        Self {
            device,
            consent: None,
            vault,
            watching: false,
            last_platform: None,
            pending_batch: Vec::new(),
        }
    }

    pub fn set_consent(&mut self, consent: ScanConsent) {
        if !consent.active || consent.mode == ScanMode::Off || consent.scopes.is_empty() {
            let _ = self.withdraw_consent();
            return;
        }
        if consent.mode != ScanMode::Continuous {
            self.watching = false;
        }
        self.consent = Some(consent);
    }

    pub fn withdraw_consent(&mut self) -> usize {
        if let Some(consent) = &mut self.consent {
            consent.withdraw();
        }
        self.watching = false;
        let discarded = self.pending_batch.len();
        self.pending_batch.clear();
        discarded
    }

    #[must_use]
    pub fn is_watching(&self) -> bool {
        self.watching
    }

    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.pending_batch.len()
    }

    pub fn scan_once(
        &mut self,
        adapter: &mut dyn MachineAdapter,
    ) -> Result<InventoryDelta, InventoryError> {
        let scopes = self.require_active_scopes(false)?;
        self.collect_full(adapter, &scopes)
    }

    pub fn start_continuous(
        &mut self,
        adapter: &mut dyn MachineAdapter,
    ) -> Result<InventoryDelta, InventoryError> {
        let scopes = self.require_active_scopes(true)?;
        let delta = self.collect_full(adapter, &scopes)?;
        self.watching = true;
        Ok(delta)
    }

    pub fn stage_incremental(
        &mut self,
        adapter: &mut dyn MachineAdapter,
    ) -> Result<usize, InventoryError> {
        if !self.watching {
            return Err(InventoryError::ConsentRequired);
        }
        let scopes = self.require_active_scopes(true)?;
        let platform = adapter.platform();
        self.last_platform = Some(platform);
        let raw_changes = adapter.poll_changes()?;
        let mut staged = 0usize;
        for change in raw_changes {
            match change {
                RawChange::VariableUpdated { name, value } if scopes.contains(&Scope::Variables) => {
                    match sanitize_variable(&name, &value, &self.vault) {
                        Ok(sanitized) => {
                            self.pending_batch.push(PendingObservation::Upsert(
                                ItemId::new(Scope::Variables, name),
                                sanitized,
                            ));
                        }
                        Err(reason) => {
                            self.pending_batch.push(PendingObservation::Omit(OmittedEntry {
                                scope: Scope::Variables,
                                key: name,
                                reason,
                            }));
                        }
                    }
                    staged = staged.saturating_add(1);
                }
                RawChange::VariableRemoved { name } if scopes.contains(&Scope::Variables) => {
                    self.pending_batch
                        .push(PendingObservation::Remove(ItemId::new(Scope::Variables, name)));
                    staged = staged.saturating_add(1);
                }
                RawChange::DotfileUpdated { path, content } if scopes.contains(&Scope::Dotfiles) => {
                    match sanitize_dotfile(&path, &content, &self.vault) {
                        Ok((normalized, sanitized)) => {
                            self.pending_batch.push(PendingObservation::Upsert(
                                ItemId::new(Scope::Dotfiles, normalized),
                                sanitized,
                            ));
                        }
                        Err(reason) => {
                            self.pending_batch.push(PendingObservation::Omit(OmittedEntry {
                                scope: Scope::Dotfiles,
                                key: path,
                                reason,
                            }));
                        }
                    }
                    staged = staged.saturating_add(1);
                }
                RawChange::DotfileRemoved { path } if scopes.contains(&Scope::Dotfiles) => {
                    self.pending_batch
                        .push(PendingObservation::Remove(ItemId::new(Scope::Dotfiles, path)));
                    staged = staged.saturating_add(1);
                }
                RawChange::PackageUpdated(pkg) if scopes.contains(&Scope::Packages) => {
                    match sanitize_package(&pkg.manager, &pkg.name, &pkg.version, &self.vault) {
                        Ok((id, sanitized)) => {
                            self.pending_batch
                                .push(PendingObservation::Upsert(id, sanitized));
                        }
                        Err(reason) => {
                            self.pending_batch.push(PendingObservation::Omit(OmittedEntry {
                                scope: Scope::Packages,
                                key: format!("{}:{}", pkg.manager, pkg.name),
                                reason,
                            }));
                        }
                    }
                    staged = staged.saturating_add(1);
                }
                RawChange::PackageRemoved { manager, name } if scopes.contains(&Scope::Packages) => {
                    self.pending_batch.push(PendingObservation::Remove(ItemId::new(
                        Scope::Packages,
                        format!("{manager}:{name}"),
                    )));
                    staged = staged.saturating_add(1);
                }
                RawChange::ResourcesUpdated(res) if scopes.contains(&Scope::Resources) => {
                    match sanitize_resources(
                        &res.os,
                        &res.arch,
                        res.cpu_cores,
                        res.memory_mb,
                        res.disk_free_mb,
                        &self.vault,
                    ) {
                        Ok((id, sanitized)) => {
                            self.pending_batch
                                .push(PendingObservation::Upsert(id, sanitized));
                        }
                        Err(reason) => {
                            self.pending_batch.push(PendingObservation::Omit(OmittedEntry {
                                scope: Scope::Resources,
                                key: "host".to_owned(),
                                reason,
                            }));
                        }
                    }
                    staged = staged.saturating_add(1);
                }
                _ => {}
            }
        }
        Ok(staged)
    }

    pub fn flush_pending(&mut self) -> Result<Option<InventoryDelta>, InventoryError> {
        if !self.watching {
            return Err(InventoryError::ConsentRequired);
        }
        let _scopes = self.require_active_scopes(true)?;
        if self.pending_batch.is_empty() {
            return Ok(None);
        }
        let platform = self.last_platform.unwrap_or(Platform::Linux);
        let mut upserted = BTreeMap::new();
        let mut removed = BTreeSet::new();
        let mut omitted = Vec::new();
        for obs in std::mem::take(&mut self.pending_batch) {
            match obs {
                PendingObservation::Upsert(id, value) => {
                    removed.remove(&id);
                    upserted.insert(id, value);
                }
                PendingObservation::Remove(id) => {
                    upserted.remove(&id);
                    removed.insert(id);
                }
                PendingObservation::Omit(entry) => {
                    omitted.push(entry);
                }
            }
        }
        Ok(Some(InventoryDelta {
            platform,
            upserted,
            removed,
            omitted,
            full_scopes: BTreeSet::new(),
        }))
    }

    pub fn poll_incremental(
        &mut self,
        adapter: &mut dyn MachineAdapter,
    ) -> Result<Option<InventoryDelta>, InventoryError> {
        let _staged = self.stage_incremental(adapter)?;
        self.flush_pending()
    }

    fn require_active_scopes(&self, require_continuous: bool) -> Result<BTreeSet<Scope>, InventoryError> {
        let consent = self.consent.as_ref().ok_or(InventoryError::ConsentRequired)?;
        if consent.device != self.device {
            return Err(InventoryError::DeviceMismatch);
        }
        if !consent.active || consent.mode == ScanMode::Off || consent.scopes.is_empty() {
            return Err(InventoryError::ConsentRequired);
        }
        if require_continuous && consent.mode != ScanMode::Continuous {
            return Err(InventoryError::ConsentRequired);
        }
        Ok(consent.scopes.clone())
    }

    fn collect_full(
        &mut self,
        adapter: &mut dyn MachineAdapter,
        scopes: &BTreeSet<Scope>,
    ) -> Result<InventoryDelta, InventoryError> {
        let platform = adapter.platform();
        self.last_platform = Some(platform);
        let mut upserted = BTreeMap::new();
        let mut omitted = Vec::new();

        if scopes.contains(&Scope::Variables) {
            let vars = adapter.read_variables()?;
            for (name, value) in vars {
                match sanitize_variable(&name, &value, &self.vault) {
                    Ok(sanitized) => {
                        upserted.insert(ItemId::new(Scope::Variables, name), sanitized);
                    }
                    Err(reason) => omitted.push(OmittedEntry {
                        scope: Scope::Variables,
                        key: name,
                        reason,
                    }),
                }
            }
        }

        if scopes.contains(&Scope::Dotfiles) {
            let files = adapter.read_dotfiles()?;
            for (path, content) in files {
                match sanitize_dotfile(&path, &content, &self.vault) {
                    Ok((normalized, sanitized)) => {
                        upserted.insert(ItemId::new(Scope::Dotfiles, normalized), sanitized);
                    }
                    Err(reason) => omitted.push(OmittedEntry {
                        scope: Scope::Dotfiles,
                        key: path,
                        reason,
                    }),
                }
            }
        }

        if scopes.contains(&Scope::Packages) {
            let packages = adapter.read_packages()?;
            for pkg in packages {
                match sanitize_package(&pkg.manager, &pkg.name, &pkg.version, &self.vault) {
                    Ok((id, sanitized)) => {
                        upserted.insert(id, sanitized);
                    }
                    Err(reason) => omitted.push(OmittedEntry {
                        scope: Scope::Packages,
                        key: format!("{}:{}", pkg.manager, pkg.name),
                        reason,
                    }),
                }
            }
        }

        if scopes.contains(&Scope::Resources) {
            let res = adapter.read_resources()?;
            match sanitize_resources(
                &res.os,
                &res.arch,
                res.cpu_cores,
                res.memory_mb,
                res.disk_free_mb,
                &self.vault,
            ) {
                Ok((id, sanitized)) => {
                    upserted.insert(id, sanitized);
                }
                Err(reason) => omitted.push(OmittedEntry {
                    scope: Scope::Resources,
                    key: "host".to_owned(),
                    reason,
                }),
            }
        }

        Ok(InventoryDelta {
            platform,
            upserted,
            removed: BTreeSet::new(),
            omitted,
            full_scopes: scopes.clone(),
        })
    }
}
