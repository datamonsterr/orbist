use std::{
    fs, io,
    path::{Path, PathBuf},
};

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

#[derive(Debug, Clone)]
pub struct FileInstaller {
    root: PathBuf,
}

impl FileInstaller {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        orbist_trace::skip!("Constructor; installs are traced by the apply request");
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        orbist_trace::skip!("Accessor");
        &self.root
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        orbist_trace::skip!("Pure name check; the apply request records the outcome");
        let valid = !name.is_empty()
            && !name.starts_with('.')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        valid.then(|| self.root.join(name))
    }

    fn write(&self, path: &Path, value: &str) -> io::Result<()> {
        orbist_trace::skip!("Helper; the apply request records the verified outcome");
        fs::create_dir_all(&self.root)?;
        let temporary = path.with_extension("installing");
        fs::write(&temporary, value)?;
        fs::rename(&temporary, path)
    }
}

impl Installer for FileInstaller {
    fn installed(&self, name: &str) -> Option<String> {
        orbist_trace::skip!("Read-back; the apply request records the verified outcome");
        fs::read_to_string(self.path(name)?).ok()
    }

    fn install(&mut self, name: &str, value: &str) {
        orbist_trace::skip!("The apply request records the verified outcome");
        if let Some(path) = self.path(name) {
            self.write(&path, value).ok();
        }
    }
}
