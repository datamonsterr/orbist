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

/// Reads and writes one device's installed setting values.
///
/// [`FileInstaller`] is the production implementation. Tests and the
/// simulation substitute an in-memory table.
pub trait Installer {
    /// The value currently installed under `name`, if any.
    fn installed(&self, name: &str) -> Option<String>;

    /// Installs `value` under `name`. A failed write is reported by the
    /// caller reading the value back, so this does not return an error.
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

/// Applies one setting to a device and records the verified receipt.
///
/// This is the single entry point for every caller, including the
/// per-device settings picker. A `wanted` revision no newer than the recorded
/// receipt returns the recorded receipt without touching the installer. The
/// value is installed only when the read-back differs, and the receipt is
/// journaled only after the read-back matches `wanted.value`, otherwise
/// [`ApplyError::Unverified`]. Applying the same revision twice installs once.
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

/// Every receipt this journal holds, one per setting name.
pub fn applied_settings(journal: &impl Durable) -> Result<Vec<Applied>, ReplicaError> {
    journal
        .records(Scope::Engine)?
        .into_iter()
        .filter(|record| record.key.starts_with("applied/"))
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .collect()
}

/// Production [`Installer`]: one file per setting under a private directory.
///
/// Names may hold ASCII letters, digits, `-`, `_` and interior dots. Any other
/// name (path separators, a leading dot, empty) is never read or written, so a
/// setting name cannot escape the directory. Writes go through a temporary file
/// and a rename, so a crash leaves the old value or the new one.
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

    /// The directory holding the installed values.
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
