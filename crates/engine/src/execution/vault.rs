mod access;
pub use access::{SecretRead, TaskVault};
mod sealed;
mod store;
use std::{
    fmt::Debug,
    path::Path,
    process::{Command, ExitStatus},
};
use store::Store;

use super::{Scrubbed, Scrubber};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};

const SERVICE: &str = "orbist";
const OFFLINE: &str = "no secret service";

#[cfg(target_os = "linux")]
fn connection_error(error: keyring::Error) -> VaultError {
    if let keyring::Error::PlatformFailure(cause) = &error {
        match cause.downcast_ref::<secret_service::Error>() {
            Some(secret_service::Error::Unavailable) => return VaultError(OFFLINE.into()),
            Some(secret_service::Error::Zbus(zbus::Error::MethodError(name, _, _)))
                if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown" =>
            {
                return VaultError(OFFLINE.into());
            }
            _ => {}
        }
    }
    unavailable(error)
}

#[derive(Debug, thiserror::Error)]
#[error("the system keyring failed: {0}")]
pub struct VaultError(pub String);

pub trait Vault: Debug + Send + Sync {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError>;

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError>;

    fn remove(&self, name: &str) -> Result<(), VaultError>;

    fn load_or_create(
        &self,
        name: &str,
        create: &dyn Fn() -> Result<SecretString, VaultError>,
    ) -> Result<SecretString, VaultError> {
        static CREATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = CREATION.lock().map_err(unavailable)?;
        if let Some(secret) = self.load(name)? {
            return Ok(secret);
        }
        let secret = create()?;
        self.store(name, &secret)?;
        Ok(secret)
    }

    fn contains(&self, name: &str) -> Result<bool, VaultError> {
        self.load(name).map(|secret| secret.is_some())
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Keyring;

impl Keyring {
    pub fn accounts() -> Result<Vec<String>, VaultError> {
        orbist_trace::skip!("Credential identifiers stay out of traces");
        let filter = std::collections::HashMap::from([("service", SERVICE)]);
        #[cfg(target_os = "linux")]
        let entries = {
            use keyring_core::api::CredentialStoreApi;
            let store =
                zbus_secret_service_keyring_store::Store::new().map_err(connection_error)?;
            store.search(&filter).map_err(unavailable)?
        };
        #[cfg(not(target_os = "linux"))]
        let entries = {
            keyring::Entry::store_status()
                .as_ref()
                .map_err(unavailable)?;
            let filter = if cfg!(windows) {
                std::collections::HashMap::new()
            } else {
                filter
            };
            keyring_core::Entry::search(&filter).map_err(unavailable)?
        };
        let mut accounts = Vec::new();
        for entry in entries {
            match entry.get_specifiers() {
                Some((service, user)) if service == SERVICE => accounts.push(user),
                None if !cfg!(windows) => return Err(unavailable(())),
                _ => {}
            }
        }
        accounts.sort();
        Ok(accounts)
    }

    #[cfg(target_os = "linux")]
    fn entry(name: &str) -> Result<keyring::Entry, VaultError> {
        use keyring_core::api::CredentialStoreApi;
        let store = zbus_secret_service_keyring_store::Store::new().map_err(connection_error)?;
        Ok(keyring::Entry {
            inner: store.build(SERVICE, name, None).map_err(unavailable)?,
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn entry(name: &str) -> Result<keyring::Entry, VaultError> {
        keyring::Entry::new(SERVICE, name).map_err(unavailable)
    }
}

impl Vault for Keyring {
    fn contains(&self, name: &str) -> Result<bool, VaultError> {
        match Self::entry(name)?.inner.get_attributes() {
            Ok(_) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(error) => Err(unavailable(error)),
        }
    }

    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        Self::entry(name)?
            .set_password(secret.expose_secret())
            .map_err(unavailable)
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        match Self::entry(name)?.get_password() {
            Ok(secret) => Ok(Some(SecretString::from(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(unavailable(error)),
        }
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(unavailable(error)),
        }
    }
}

pub struct DeviceVault {
    keyring: Box<dyn Vault>,

    folder: std::path::PathBuf,
    scope: String,
}

impl Debug for DeviceVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceVault").finish_non_exhaustive()
    }
}

impl DeviceVault {
    #[must_use]
    pub fn new(data: &Path) -> Self {
        Self::with_keyring(data, Box::new(Keyring))
    }

    fn with_keyring(data: &Path, keyring: Box<dyn Vault>) -> Self {
        let folder = data.join("vault");
        let digest = Sha256::digest(folder.as_os_str().as_encoded_bytes());
        let scope = URL_SAFE_NO_PAD.encode(&digest[..12]);
        Self {
            keyring,

            folder,
            scope,
        }
    }

    pub fn protect_output(&self) -> Result<(), VaultError> {
        orbist_trace::skip!("Vault entry names and values stay private");
        let entries = match std::fs::read_dir(&self.folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(unavailable(error)),
        };
        let mut names = std::collections::BTreeSet::new();
        for entry in entries {
            let file = entry
                .map_err(unavailable)?
                .file_name()
                .into_string()
                .map_err(unavailable)?;
            if let Some(name) = file
                .strip_prefix(".source-")
                .or_else(|| file.strip_prefix(".sealed-"))
            {
                names.insert(name.to_owned());
            } else if !file.starts_with('.') {
                names.insert(file);
            }
        }
        for name in names {
            if let Some(value) = self.load(&name)? {
                Scrubber::protect(&value);
            }
        }
        Ok(())
    }

    fn entry(&self, name: &str) -> String {
        format!("{name}.{}", self.scope)
    }

    fn storage(&self, name: &str) -> Result<Record, VaultError> {
        let simple = !name.is_empty()
            && name.len() <= 128
            && !name.starts_with('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !simple {
            return Err(VaultError("the secret name is not allowed".into()));
        }
        let store = Store::open(&self.folder)?;
        let file = format!(".sealed-{name}");
        let source = format!(".source-{name}");
        let entry = self.entry(name);
        let legacy = store.read_value(name, 64 * 1024)?;
        let marker = store.read_value(&source, 6)?;
        let sealed = store.read_value(&file, MAX_SEALED)?;
        let authority = match (marker.as_deref().map(Vec::as_slice), sealed) {
            (Some(b"native"), stale) => {
                if let Some(mut bytes) = stale {
                    sealed::open(&store.master(false)?, &entry, &mut bytes)?;
                    store.remove(&file)?;
                }
                Authority::Native
            }
            (None | Some(b"sealed"), Some(mut bytes)) => {
                let value = sealed::open(&store.master(false)?, &entry, &mut bytes)?;
                if marker.is_none() {
                    store.write(&source, b"sealed")?;
                }
                Authority::Sealed(value)
            }
            (None, None) => Authority::Unmarked,
            _ => return Err(unavailable(())),
        };
        Ok(Record {
            store,
            file,
            source,
            entry,
            legacy,
            authority,
        })
    }
}

enum Authority {
    Unmarked,
    Native,
    Sealed(Option<SecretString>),
}

struct Record {
    store: Store,
    file: String,
    source: String,
    entry: String,
    legacy: Option<secrecy::zeroize::Zeroizing<Vec<u8>>>,
    authority: Authority,
}

impl Record {
    fn headless(&self, error: &VaultError) -> bool {
        error.0 == OFFLINE && !matches!(self.authority, Authority::Native) && self.legacy.is_none()
    }

    fn mark_native(&self) -> Result<(), VaultError> {
        if !matches!(self.authority, Authority::Native) {
            self.store.write(&self.source, b"native")?;
        }
        Ok(())
    }

    fn write_sealed(&self, name: &str, value: &str) -> Result<(), VaultError> {
        let bytes = sealed::seal(&self.store.master(true)?, &self.entry, value)?;
        self.store.write(&self.file, &bytes)?;
        self.store.write(&self.source, b"sealed")?;
        self.store.remove(name)
    }
}

fn unavailable<T>(_: T) -> VaultError {
    VaultError("credential storage unavailable".into())
}

fn validate_plaintext(value: &str) -> Result<(), VaultError> {
    if value.trim().is_empty() || value.len() > 64 * 1024 || value.contains('\0') {
        return Err(VaultError("invalid credential".into()));
    }
    Ok(())
}

const MAX_SEALED: u64 = 64 * 1024 + 128;

impl DeviceVault {
    fn load_locked(&self, name: &str, record: &Record) -> Result<Option<SecretString>, VaultError> {
        if let Authority::Sealed(secret) = &record.authority {
            if record.legacy.is_some() {
                record.store.remove(name)?;
            }
            return Ok(secret.clone());
        }
        let native = self.keyring.load(&record.entry)?;
        if let Some(secret) = &native {
            validate_plaintext(secret.expose_secret())?;
            record.mark_native()?;
        }
        if matches!(record.authority, Authority::Native) && native.is_none() {
            return Err(unavailable(()));
        }
        let Some(bytes) = &record.legacy else {
            return Ok(native);
        };
        let value = std::str::from_utf8(bytes).map_err(unavailable)?;
        validate_plaintext(value)?;
        if let Some(secret) = native {
            if secret.expose_secret() != value {
                return Err(unavailable(()));
            }
            record.store.remove(name)?;
            return Ok(Some(secret));
        }
        if name == super::spill::KEY_NAME {
            super::spill::decode_key(value).map_err(unavailable)?;
        }
        let secret = SecretString::from(value);
        self.keyring.store(&record.entry, &secret)?;
        record.mark_native()?;
        record.store.remove(name)?;
        Ok(Some(secret))
    }

    fn store_locked(
        &self,
        name: &str,
        record: &Record,
        secret: &SecretString,
    ) -> Result<(), VaultError> {
        match self.keyring.store(&record.entry, secret) {
            Ok(()) => {
                record.mark_native()?;
                record.store.remove(name)?;
                record.store.remove(&record.file)
            }
            Err(error) if record.headless(&error) => {
                record.write_sealed(name, secret.expose_secret())
            }
            Err(error) => Err(error),
        }
    }
}

impl Vault for DeviceVault {
    fn contains(&self, name: &str) -> Result<bool, VaultError> {
        let record = self.storage(name)?;
        if let Authority::Sealed(secret) = &record.authority {
            return Ok(secret.is_some());
        }
        if record.legacy.is_some() {
            return self
                .load_locked(name, &record)
                .map(|secret| secret.is_some());
        }
        match self.keyring.contains(&record.entry) {
            Ok(true) => {
                record.mark_native()?;
                Ok(true)
            }
            Ok(false) if matches!(record.authority, Authority::Native) => Err(unavailable(())),
            Ok(false) => Ok(false),
            Err(error) if record.headless(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        validate_plaintext(secret.expose_secret())?;
        orbist_trace::skip!("Protect the new credential before storage or use");
        Scrubber::protect(secret);
        self.store_locked(name, &self.storage(name)?, secret)
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        let record = self.storage(name)?;
        orbist_trace::skip!("Only the vault and redactor see loaded credentials");
        match self.load_locked(name, &record) {
            Ok(Some(value)) => {
                Scrubber::protect(&value);
                Ok(Some(value))
            }
            Err(error) if record.headless(&error) => Ok(None),
            result => result,
        }
    }

    fn load_or_create(
        &self,
        name: &str,
        create: &dyn Fn() -> Result<SecretString, VaultError>,
    ) -> Result<SecretString, VaultError> {
        let record = self.storage(name)?;
        let headless = match self.load_locked(name, &record) {
            Ok(Some(secret)) => {
                Scrubber::protect(&secret);
                return Ok(secret);
            }
            Ok(None) => false,
            Err(error) if record.headless(&error) => true,
            Err(error) => return Err(error),
        };
        if name == super::spill::KEY_NAME {
            match self
                .folder
                .with_file_name("system1-spills")
                .symlink_metadata()
            {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(unavailable(())),
            }
        }
        let secret = create()?;
        validate_plaintext(secret.expose_secret())?;
        orbist_trace::skip!("Protect the generated credential before storage");
        Scrubber::protect(&secret);
        if headless {
            record.write_sealed(name, secret.expose_secret())?;
        } else {
            self.store_locked(name, &record, &secret)?;
        }
        Ok(secret)
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        let record = self.storage(name)?;
        match self.keyring.remove(&record.entry) {
            Ok(()) => {
                record.store.remove(name)?;
                record.store.remove(&record.file)?;
                record.store.remove(&record.source)
            }
            Err(error)
                if error.0 == OFFLINE && matches!(record.authority, Authority::Sealed(_)) =>
            {
                record.write_sealed(name, "")
            }
            Err(error) => Err(error),
        }
    }
}

pub struct ChildGrant<'a> {
    pub program: &'a Path,
    pub args: &'a [&'a str],
    pub variable: &'a str,
    pub reference: &'a str,
}

#[derive(Debug)]
pub struct ChildOutput {
    pub status: ExitStatus,
    pub stdout: Scrubbed,
    pub stderr: Scrubbed,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum LaunchError {
    #[error("the requested child is outside the grant")]
    Denied,
    #[error("waiting for vault access")]
    WaitingForVault,
    #[error("the credential is missing or unusable")]
    Missing,
    #[error("the child could not run")]
    Failed,
}

impl ChildGrant<'_> {
    pub fn run(
        &self,
        vault: &dyn Vault,
        program: &Path,
        args: &[&str],
    ) -> Result<ChildOutput, LaunchError> {
        if !program.is_absolute()
            || self.program.as_os_str() != program.as_os_str()
            || self.args != args
            || self.variable.is_empty()
            || self.variable.contains(['=', '\0'])
            || self.reference.is_empty()
        {
            return Err(LaunchError::Denied);
        }
        let secret = vault
            .load(self.reference)
            .map_err(|_| LaunchError::WaitingForVault)?
            .filter(|value| {
                !value.expose_secret().is_empty() && !value.expose_secret().contains('\0')
            })
            .ok_or(LaunchError::Missing)?;
        let scrubber = Scrubber::new([secret.clone()]).map_err(|_| LaunchError::Failed)?;
        let output = Command::new(program)
            .args(args)
            .env_clear()
            .env(self.variable, secret.expose_secret())
            .output()
            .map_err(|_| LaunchError::Failed)?;
        Ok(ChildOutput {
            status: output.status,
            stdout: scrubber.text(&String::from_utf8_lossy(&output.stdout)),
            stderr: scrubber.text(&String::from_utf8_lossy(&output.stderr)),
        })
    }
}

#[cfg(test)]
mod tests;
