use super::{DeviceVault, Store, Vault, VaultError, unavailable};
use secrecy::SecretString;
use std::{path::Path, time::SystemTime};

const HISTORY: &str = ".reads";

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SecretRead {
    pub name: String,
    pub scope: String,
    pub seconds: u64,
}

#[derive(Debug)]
pub struct TaskVault {
    device: DeviceVault,
    scope: &'static str,
}

fn reads(store: &Store) -> Result<Vec<SecretRead>, VaultError> {
    orbist_trace::skip!("Access metadata stays on this computer");
    store.read_value(HISTORY, 16 * 1024 * 1024)?.map_or_else(
        || Ok(Vec::new()),
        |bytes| serde_json::from_slice(&bytes).map_err(unavailable),
    )
}

impl TaskVault {
    #[must_use]
    pub fn new(data: &Path, scope: &'static str) -> Self {
        orbist_trace::skip!("Binds the caller's disclosure scope without reading a credential");
        Self {
            device: DeviceVault::new(data),
            scope,
        }
    }

    #[must_use]
    pub fn status(&self) -> (&'static str, bool) {
        orbist_trace::skip!("Credential store availability is local settings data");
        match self
            .device
            .keyring
            .load(&self.device.entry("settings-probe"))
        {
            Ok(_) => ("System keyring", true),
            Err(error) if cfg!(unix) && error.0 == super::OFFLINE => {
                ("Secret Service unavailable · sealed device vault", true)
            }
            Err(_) => ("System keyring locked or unavailable", false),
        }
    }

    pub fn history(&self) -> Result<Vec<SecretRead>, VaultError> {
        orbist_trace::skip!("Read history is private to the device");
        reads(&Store::open(&self.device.folder)?)
    }

    pub fn clear(&self) -> Result<(), VaultError> {
        orbist_trace::event!("vault.history_cleared");
        Store::open(&self.device.folder)?.remove(HISTORY)
    }

    pub fn export(&self) -> Result<std::path::PathBuf, VaultError> {
        orbist_trace::event!("vault.history_export");
        let store = Store::open(&self.device.folder)?;
        let name = ".access-history.json";
        store.write(
            name,
            &serde_json::to_vec_pretty(&reads(&store)?).map_err(unavailable)?,
        )?;
        Ok(self.device.folder.join(name))
    }
}

impl Vault for TaskVault {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        orbist_trace::skip!("Credential contents and names must remain private");
        self.device.store(&format!("desktop-{name}"), secret)
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        orbist_trace::skip!("Credential names must remain private");
        self.device.remove(&format!("desktop-{name}"))
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        orbist_trace::skip!("Disclosure details belong only in local history");
        let value = self.device.load(&format!("desktop-{name}"))?;
        if value.is_some() {
            let store = Store::open(&self.device.folder)?;
            let mut history = reads(&store)?;
            history.push(SecretRead {
                name: name.to_owned(),
                scope: self.scope.to_owned(),
                seconds: SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_err(unavailable)?
                    .as_secs(),
            });
            let bytes = serde_json::to_vec(&history).map_err(unavailable)?;
            if bytes.len() > 16 * 1024 * 1024 {
                return Err(unavailable(()));
            }
            store.write(HISTORY, &bytes)?;
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution::vault::tests::Memory;
    use std::sync::{Arc, atomic::Ordering};

    #[test]
    fn keyring_recovery_and_reads_are_scoped_to_this_device() {
        let data = tempfile::tempdir().unwrap();
        let ring = Arc::new(Memory::default());
        let vault = TaskVault {
            device: DeviceVault::with_keyring(data.path(), Box::new(ring.clone())),
            scope: "test task",
        };
        ring.fail.store(true, Ordering::SeqCst);
        assert!(!vault.status().1);
        ring.fail.store(false, Ordering::SeqCst);
        assert_eq!(vault.status(), ("System keyring", true));
        vault
            .store("KEY", &SecretString::from("planted-value"))
            .unwrap();
        assert!(vault.history().unwrap().is_empty());
        assert!(vault.load("KEY").unwrap().is_some());
        let log = std::fs::read_to_string(vault.export().unwrap()).unwrap();
        assert!(log.contains("test task") && !log.contains("planted-value"));
        vault.clear().unwrap();
        assert!(vault.history().unwrap().is_empty());
    }
}
