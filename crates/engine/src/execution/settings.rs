pub mod system1;
use std::collections::{BTreeMap, BTreeSet};

use orbist_fleet::{Applied, Coordinator, Durable, ReplicaError};
use orbist_protocol::PeerIdentity;
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub revision: u64,
    pub value: Option<String>,
    pub applied: Option<Applied>,
    pub conflicts: Vec<String>,
}

impl Setting {
    #[must_use]
    pub fn applied_revision(&self) -> u64 {
        self.applied.as_ref().map_or(0, |applied| applied.revision)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SettingError {
    #[error("the chosen value is not among the conflicting edits")]
    NotOffered,
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn key(name: &str) -> String {
    format!("setting/{name}")
}

fn save(journal: &mut impl Durable, name: &str, setting: &Setting) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(key(name), setting)?])
}

pub fn setting(journal: &impl Durable, name: &str) -> Result<Setting, ReplicaError> {
    Ok(journal::read(journal, &key(name))?.unwrap_or_default())
}

pub fn edit_setting(
    journal: &mut impl Durable,
    name: &str,
    base: u64,
    value: &str,
) -> Result<(), ReplicaError> {
    let mut current = setting(journal, name)?;
    if current.conflicts.is_empty() && base == current.revision {
        current.revision += 1;
        current.value = Some(value.to_owned());
    } else {
        if current.conflicts.is_empty() {
            current.conflicts.extend(current.value.clone());
        }
        current.conflicts.push(value.to_owned());
    }
    save(journal, name, &current)
}

pub fn resolve_setting(
    journal: &mut impl Durable,
    name: &str,
    value: &str,
) -> Result<(), SettingError> {
    let mut current = setting(journal, name)?;
    if !current.conflicts.iter().any(|offered| offered == value) {
        return Err(SettingError::NotOffered);
    }
    current.revision += 1;
    current.value = Some(value.to_owned());
    current.conflicts.clear();
    Ok(save(journal, name, &current)?)
}

pub fn pending_setting(
    journal: &impl Durable,
    name: &str,
) -> Result<Option<Applied>, ReplicaError> {
    let current = setting(journal, name)?;
    let due = current.conflicts.is_empty() && current.revision > current.applied_revision();
    Ok(current.value.filter(|_| due).map(|value| Applied {
        name: name.to_owned(),
        revision: current.revision,
        value,
    }))
}

pub fn acknowledge_setting(
    journal: &mut impl Durable,
    receipt: &Applied,
) -> Result<(), ReplicaError> {
    let mut current = setting(journal, &receipt.name)?;
    if receipt.name.starts_with("system1/")
        && (pending_setting(journal, &receipt.name)?.as_ref() != Some(receipt)
            || !system1::supported(&receipt.value))
    {
        return Ok(());
    }
    if receipt.revision <= current.applied_revision() || receipt.revision > current.revision {
        return Ok(());
    }
    current.applied = Some(receipt.clone());
    save(journal, &receipt.name, &current)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compatibility {
    pub applied: BTreeMap<String, String>,
    pub unsupported: BTreeSet<String>,
}

fn applied_key(machine: &str, name: &str) -> String {
    format!("applied/{machine}/{name}")
}

fn unsupported_key(machine: &str, name: &str) -> String {
    format!("unsupported/{machine}/{name}")
}

pub fn record_applied(
    journal: &mut impl Durable,
    home: &Coordinator,
    peer: &PeerIdentity,
    receipt: &Applied,
) -> Result<(), ReplicaError> {
    if (receipt.name.starts_with("system1/")
        && (!system1::belongs_to(&receipt.name, &peer.node_key.0)
            || !system1::supported(&receipt.value)))
        || home.confirms(peer).is_err()
        || pending_setting(journal, &receipt.name)?.as_ref() != Some(receipt)
    {
        return Ok(());
    }
    let machine = &peer.device_name;
    let mut current = setting(journal, &receipt.name)?;
    current.applied = Some(receipt.clone());
    journal.record(&[
        journal::put(key(&receipt.name), &current)?,
        journal::put(applied_key(machine, &receipt.name), receipt)?,
        journal::delete(unsupported_key(machine, &receipt.name)),
    ])
}

pub fn record_unsupported(
    journal: &mut impl Durable,
    machine: &str,
    name: &str,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(unsupported_key(machine, name), &name)?])
}

pub fn compatibility(journal: &impl Durable, machine: &str) -> Result<Compatibility, ReplicaError> {
    let applied: Vec<Applied> = journal::scan(journal, &applied_key(machine, ""))?;
    let unsupported: Vec<String> = journal::scan(journal, &unsupported_key(machine, ""))?;
    Ok(Compatibility {
        applied: applied
            .into_iter()
            .map(|receipt| (receipt.name, receipt.value))
            .collect(),
        unsupported: unsupported.into_iter().collect(),
    })
}
