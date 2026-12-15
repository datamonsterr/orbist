mod native;
pub use native::NativeMachine;
pub mod host;
pub use host::{HostMachine, home_directory};
pub mod git;
pub mod sanitize;
pub mod scanner;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use git::{
    CommitId, CommitOutcome, GitInventory, OutgoingCommit, OutgoingReview, PushOptIn,
    RemoteDestination, RemoteKind,
};
pub use sanitize::{OmissionReason, OmittedEntry, VaultCatalog, sanitize_value_checked};
pub use scanner::{
    MachineAdapter, MachineScanner, RawChange, RawPackage, RawResources, SimulatedAdapter,
};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InventoryError {
    #[error("invalid inventory input: {0}")]
    InvalidInput(String),
    #[error("explicit active consent is required for machine inventory")]
    ConsentRequired,
    #[error("consent device does not match scanner target")]
    DeviceMismatch,
    #[error("secret or disallowed credential content detected")]
    SecretDetected,
    #[error("inventory base commit mismatch: expected {expected:?}, actual {actual:?}")]
    BaseMismatch {
        expected: Option<String>,
        actual: Option<String>,
    },
    #[error("push destination must be explicitly verified as private")]
    DestinationNotPrivate,
    #[error("push was not approved")]
    PushDenied,
    #[error("remote URL changed; reauthorization required")]
    RemoteChanged {},
    #[error("outgoing history changed since review; re-review required")]
    ReviewRequired,
    #[error("outgoing history contains unrelated commits: {0:?}")]
    UnrelatedCommits(Vec<String>),
    #[error("remote rejected push as non-fast-forward; local commits retained")]
    NonFastForward,
    #[error("git command failed: {0}")]
    GitFailed(String),
    #[error("inventory IO error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Variables,
    Dotfiles,
    Packages,
    Resources,
}

impl Scope {
    pub const ALL: [Self; 4] = [
        Self::Variables,
        Self::Dotfiles,
        Self::Packages,
        Self::Resources,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanMode {
    Off,
    Once,
    Continuous,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DeviceId(String);

impl DeviceId {
    pub fn new(value: impl Into<String>) -> Result<Self, InventoryError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(InventoryError::InvalidInput("invalid device id".to_owned()));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ConsentId(String);

impl ConsentId {
    pub fn new(value: impl Into<String>) -> Result<Self, InventoryError> {
        let value = value.into();
        if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
            return Err(InventoryError::InvalidInput(
                "invalid consent id".to_owned(),
            ));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanConsent {
    pub id: ConsentId,
    pub device: DeviceId,
    pub mode: ScanMode,
    pub scopes: BTreeSet<Scope>,
    pub active: bool,
    pub revision: u64,
}

impl ScanConsent {
    #[must_use]
    pub fn new(id: ConsentId, device: DeviceId, mode: ScanMode, scopes: BTreeSet<Scope>) -> Self {
        let active = mode != ScanMode::Off && !scopes.is_empty();
        Self {
            id,
            device,
            mode,
            scopes,
            active,
            revision: 1,
        }
    }

    pub fn withdraw(&mut self) {
        self.active = false;
        self.mode = ScanMode::Off;
        self.revision = self.revision.saturating_add(1);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ItemId {
    pub scope: Scope,
    pub key: String,
}

impl ItemId {
    #[must_use]
    pub fn new(scope: Scope, key: impl Into<String>) -> Self {
        Self {
            scope,
            key: key.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum SanitizedValue {
    Text(String),
    VaultRef(String),
    Fields(BTreeMap<String, SanitizedValue>),
    List(Vec<SanitizedValue>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryItem {
    pub id: ItemId,
    pub value: SanitizedValue,
    pub revision: u64,
    pub corrected: bool,
    pub platform: Platform,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tombstone {
    pub id: ItemId,
    pub revision: u64,
    pub reason: String,
    pub retained_in_history: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", content = "payload", rename_all = "snake_case")]
pub enum InventoryChange {
    Correct(ItemId, SanitizedValue),
    Forget(ItemId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryDelta {
    pub platform: Platform,
    pub upserted: BTreeMap<ItemId, SanitizedValue>,
    pub removed: BTreeSet<ItemId>,
    pub omitted: Vec<OmittedEntry>,
    pub full_scopes: BTreeSet<Scope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRetention {
    pub retained_commits: usize,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryView {
    pub device: DeviceId,
    pub items: BTreeMap<ItemId, InventoryItem>,
    pub tombstones: BTreeMap<ItemId, Tombstone>,
    pub omitted: Vec<OmittedEntry>,
    pub retention: HistoryRetention,
}

#[derive(Debug, Clone)]
pub struct InventoryMemory {
    device: DeviceId,
    items: BTreeMap<ItemId, InventoryItem>,
    tombstones: BTreeMap<ItemId, Tombstone>,
    omitted: Vec<OmittedEntry>,
    next_revision: u64,
    retained_commits: usize,
}

impl InventoryMemory {
    #[must_use]
    pub fn new(device: DeviceId) -> Self {
        Self {
            device,
            items: BTreeMap::new(),
            tombstones: BTreeMap::new(),
            omitted: Vec::new(),
            next_revision: 1,
            retained_commits: 0,
        }
    }

    pub fn record_commit(&mut self) {
        self.retained_commits = self.retained_commits.saturating_add(1);
    }

    #[must_use]
    pub fn inspect(&self) -> InventoryView {
        let explanation = if self.retained_commits > 0 {
            format!(
                "{} prior sanitized inventory commit(s) remain in Git history; tombstones prevent forgotten items from resurfacing.",
                self.retained_commits
            )
        } else {
            "No prior inventory commits are retained in Git history.".to_owned()
        };
        InventoryView {
            device: self.device.clone(),
            items: self.items.clone(),
            tombstones: self.tombstones.clone(),
            omitted: self.omitted.clone(),
            retention: HistoryRetention {
                retained_commits: self.retained_commits,
                explanation,
            },
        }
    }

    pub fn apply_delta(&mut self, delta: &InventoryDelta) -> Result<(), InventoryError> {
        for (id, value) in &delta.upserted {
            sanitize::validate_item(id, value, &VaultCatalog::default())?;
            if self.tombstones.contains_key(id) {
                continue;
            }
            if let Some(existing) = self.items.get(id)
                && (existing.corrected
                    || (existing.value == *value && existing.platform == delta.platform))
            {
                continue;
            }
            let rev = self.bump_revision();
            self.items.insert(
                id.clone(),
                InventoryItem {
                    id: id.clone(),
                    value: value.clone(),
                    revision: rev,
                    corrected: false,
                    platform: delta.platform,
                },
            );
        }

        for id in &delta.removed {
            if let Some(existing) = self.items.get(id)
                && existing.corrected
            {
                continue;
            }
            self.items.remove(id);
        }

        if !delta.full_scopes.is_empty() {
            let stale_ids: Vec<ItemId> = self
                .items
                .iter()
                .filter(|(id, item)| {
                    delta.full_scopes.contains(&id.scope)
                        && !item.corrected
                        && !delta.upserted.contains_key(id)
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in stale_ids {
                self.items.remove(&id);
            }
        }

        self.omitted.clone_from(&delta.omitted);
        Ok(())
    }

    pub fn apply_change(&mut self, change: InventoryChange) -> Result<(), InventoryError> {
        match change {
            InventoryChange::Correct(id, value) => {
                sanitize::validate_item(&id, &value, &VaultCatalog::default())?;
                let rev = self.bump_revision();
                let platform = self
                    .items
                    .get(&id)
                    .map_or(Platform::Linux, |item| item.platform);
                self.tombstones.remove(&id);
                self.items.insert(
                    id.clone(),
                    InventoryItem {
                        id,
                        value,
                        revision: rev,
                        corrected: true,
                        platform,
                    },
                );
                Ok(())
            }
            InventoryChange::Forget(id) => {
                let rev = self.bump_revision();
                self.items.remove(&id);
                self.tombstones.insert(
                    id.clone(),
                    Tombstone {
                        id,
                        revision: rev,
                        reason: "forgotten by owner".to_owned(),
                        retained_in_history: self.retained_commits > 0,
                    },
                );
                Ok(())
            }
        }
    }

    pub fn merge_remote(
        &mut self,
        remote_items: &[InventoryItem],
        remote_tombstones: &[Tombstone],
    ) {
        for tombstone in remote_tombstones {
            let replace_tombstone = self
                .tombstones
                .get(&tombstone.id)
                .is_none_or(|local| tombstone.revision >= local.revision);
            if replace_tombstone {
                self.tombstones
                    .insert(tombstone.id.clone(), tombstone.clone());
            }
            if let Some(local_item) = self.items.get(&tombstone.id)
                && tombstone.revision >= local_item.revision
            {
                self.items.remove(&tombstone.id);
            }
            self.next_revision = self.next_revision.max(tombstone.revision.saturating_add(1));
        }

        for remote_item in remote_items {
            if sanitize::validate_item(
                &remote_item.id,
                &remote_item.value,
                &VaultCatalog::default(),
            )
            .is_err()
            {
                continue;
            }
            if let Some(tombstone) = self.tombstones.get(&remote_item.id)
                && tombstone.revision >= remote_item.revision
            {
                continue;
            }
            let should_apply = self
                .items
                .get(&remote_item.id)
                .is_none_or(|local| remote_item.revision > local.revision);
            if should_apply {
                self.tombstones.remove(&remote_item.id);
                self.items
                    .insert(remote_item.id.clone(), remote_item.clone());
            }
            self.next_revision = self
                .next_revision
                .max(remote_item.revision.saturating_add(1));
        }
    }

    fn bump_revision(&mut self) -> u64 {
        let current = self.next_revision;
        self.next_revision = self.next_revision.saturating_add(1);
        current
    }
}
