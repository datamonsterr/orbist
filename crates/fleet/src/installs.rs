use orbist_store::Scope;
use serde::{Deserialize, Serialize};

use crate::{
    Durable, ReplicaError,
    durable::{find, put},
};

pub trait Installer {
    fn installed(&self, name: &str) -> Option<String>;

    fn install(&mut self, name: &str, value: &str);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Applied {
    pub name: String,
    pub revision: u64,
    pub value: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    #[error("the installed value could not be verified")]
    Unverified,
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn key(name: &str) -> String {
    format!("applied/{name}")
}

pub fn apply_setting(
    journal: &mut impl Durable,
    installer: &mut impl Installer,
    wanted: &Applied,
) -> Result<Applied, ApplyError> {
    let current: Option<Applied> = find(journal, Scope::Engine, &key(&wanted.name))?;
    if let Some(current) = current.filter(|current| current.revision >= wanted.revision) {
        return Ok(current);
    }
    let verified = |installer: &dyn Installer| {
        installer.installed(&wanted.name).as_ref() == Some(&wanted.value)
    };
    if !verified(installer) {
        installer.install(&wanted.name, &wanted.value);
    }
    if !verified(installer) {
        return Err(ApplyError::Unverified);
    }
    journal.record(&[put(Scope::Engine, &key(&wanted.name), wanted, 0)?])?;
    Ok(wanted.clone())
}

pub fn applied_settings(journal: &impl Durable) -> Result<Vec<Applied>, ReplicaError> {
    journal
        .records(Scope::Engine)?
        .into_iter()
        .filter(|record| record.key.starts_with("applied/"))
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .collect()
}
