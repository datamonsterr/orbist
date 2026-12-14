use orbist_fleet::{Applied, Durable, ReplicaError};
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
    if receipt.revision <= current.applied_revision() || receipt.revision > current.revision {
        return Ok(());
    }
    current.applied = Some(receipt.clone());
    save(journal, &receipt.name, &current)
}
