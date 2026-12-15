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
use std::sync::atomic::{AtomicBool, Ordering};

const SERVICE: &str = "orbist";
const OFFLINE: &str = "no secret service";

fn keyring_error(error: keyring::Error) -> VaultError {
    match error {
        keyring::Error::NoDefaultStore | keyring::Error::PlatformFailure(_) => {
            VaultError(OFFLINE.into())
        }
        _ => unavailable(error),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("the system keyring failed: {0}")]
pub struct VaultError(pub String);

pub trait Vault: Debug + Send + Sync {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError>;

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError>;

    fn remove(&self, name: &str) -> Result<(), VaultError>;

    fn contains(&self, name: &str) -> Result<bool, VaultError> {
        self.load(name).map(|secret| secret.is_some())
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Keyring;

impl Keyring {
    fn entry(name: &str) -> Result<keyring::Entry, VaultError> {
        keyring::Entry::new(SERVICE, name).map_err(keyring_error)
    }
}

impl Vault for Keyring {
    fn contains(&self, name: &str) -> Result<bool, VaultError> {
        match Self::entry(name)?.inner.get_attributes() {
            Ok(_) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(error) => Err(keyring_error(error)),
        }
    }

    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        Self::entry(name)?
            .set_password(secret.expose_secret())
            .map_err(keyring_error)
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        match Self::entry(name)?.get_password() {
            Ok(secret) => Ok(Some(SecretString::from(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(keyring_error(error)),
        }
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(keyring_error(error)),
        }
    }
}

static KEYRING_DOWN: AtomicBool = AtomicBool::new(false);

pub struct DeviceVault {
    keyring: Box<dyn Vault>,
    down: &'static AtomicBool,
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
        Self::with_keyring(data, Box::new(Keyring), &KEYRING_DOWN)
    }

    fn with_keyring(data: &Path, keyring: Box<dyn Vault>, down: &'static AtomicBool) -> Self {
        let folder = data.join("vault");
        let digest = Sha256::digest(folder.as_os_str().as_encoded_bytes());
        let scope = URL_SAFE_NO_PAD.encode(&digest[..12]);
        Self {
            keyring,
            down,
            folder,
            scope,
        }
    }

    fn entry(&self, name: &str) -> String {
        format!("{name}.{}", self.scope)
    }

    fn keyring<T>(
        &self,
        call: impl FnOnce(&dyn Vault) -> Result<T, VaultError>,
    ) -> Result<Option<T>, VaultError> {
        if self.down.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match call(self.keyring.as_ref()) {
            Err(error) if error.0 == OFFLINE => {
                self.down.store(true, Ordering::Relaxed);
                Ok(None)
            }
            result => result.map(Some),
        }
    }

    fn storage(&self, name: &str) -> Result<(Store, String), VaultError> {
        let simple = !name.is_empty()
            && name.len() <= 128
            && !name.starts_with('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !simple {
            return Err(VaultError("the secret name is not allowed".into()));
        }
        Ok((Store::open(&self.folder)?, format!(".sealed-{name}")))
    }

    fn write_sealed(
        &self,
        store: &Store,
        name: &str,
        file: &str,
        value: &str,
    ) -> Result<(), VaultError> {
        let master = store.master(true)?;
        let bytes = sealed::seal(&master, &self.entry(name), value)?;
        store.write(file, &bytes)?;
        store.remove(name)
    }

    fn read_sealed(
        &self,
        store: &Store,
        name: &str,
        bytes: &mut [u8],
    ) -> Result<Option<SecretString>, VaultError> {
        sealed::open(&store.master(false)?, &self.entry(name), bytes)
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

impl Vault for DeviceVault {
    fn contains(&self, name: &str) -> Result<bool, VaultError> {
        let (store, file) = self.storage(name)?;
        if let Some(mut bytes) = store.read_value(&file, MAX_SEALED)? {
            return Ok(self.read_sealed(&store, name, &mut bytes)?.is_some());
        }
        if let Some(bytes) = store.read_value(name, 64 * 1024)? {
            validate_plaintext(std::str::from_utf8(&bytes).map_err(unavailable)?)?;
            return Ok(true);
        }
        Ok(self
            .keyring(|ring| ring.contains(&self.entry(name)))?
            .unwrap_or(false))
    }

    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        validate_plaintext(secret.expose_secret())?;
        let (store, file) = self.storage(name)?;
        if let Some(mut bytes) = store.read_value(&file, MAX_SEALED)? {
            self.read_sealed(&store, name, &mut bytes)?;
        }
        store.read_value(name, 64 * 1024)?;
        if self
            .keyring(|ring| ring.store(&self.entry(name), secret))?
            .is_some()
        {
            store.remove(name)?;
            return store.remove(&file);
        }
        self.write_sealed(&store, name, &file, secret.expose_secret())
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        let (store, file) = self.storage(name)?;
        let legacy = store.read_value(name, 64 * 1024)?;
        if let Some(mut bytes) = store.read_value(&file, MAX_SEALED)? {
            let secret = self.read_sealed(&store, name, &mut bytes)?;
            if legacy.is_some() {
                store.remove(name)?;
            }
            return Ok(secret);
        }
        let entry = self.entry(name);
        if let Some(Some(native)) = self.keyring(|ring| ring.load(&entry))? {
            if legacy.is_some() {
                store.remove(name)?;
            }
            return Ok(Some(native));
        }
        let Some(bytes) = legacy else {
            return Ok(None);
        };
        let value = std::str::from_utf8(&bytes).map_err(unavailable)?;
        validate_plaintext(value)?;
        let secret = SecretString::from(value);
        if self.keyring(|ring| ring.store(&entry, &secret))?.is_some() {
            store.remove(name)?;
        } else {
            self.write_sealed(&store, name, &file, value)?;
        }
        Ok(Some(secret))
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        let (store, file) = self.storage(name)?;
        let legacy = store.read_value(name, 64 * 1024)?;
        let mut sealed = store.read_value(&file, MAX_SEALED)?;
        if let Some(bytes) = &mut sealed {
            self.read_sealed(&store, name, bytes)?;
        }
        match self.keyring(|ring| ring.remove(&self.entry(name)))? {
            Some(()) => {
                store.remove(name)?;
                store.remove(&file)
            }
            None if legacy.is_some() || sealed.is_some() => {
                self.write_sealed(&store, name, &file, "")
            }
            None => Err(unavailable(())),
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
mod tests {
    use super::*;

    #[cfg(unix)]
    #[derive(Debug)]
    struct Locked;

    #[cfg(unix)]
    impl Vault for Locked {
        fn store(&self, _: &str, _: &SecretString) -> Result<(), VaultError> {
            Err(unavailable(()))
        }

        fn load(&self, _: &str) -> Result<Option<SecretString>, VaultError> {
            Err(unavailable(()))
        }

        fn remove(&self, _: &str) -> Result<(), VaultError> {
            Err(unavailable(()))
        }
    }

    #[cfg(unix)]
    #[test]
    fn locked_native_store_never_discloses_a_legacy_copy() {
        let data = tempfile::tempdir().unwrap();
        let down = fresh();
        let vault = DeviceVault::with_keyring(data.path(), Box::new(Locked), down);
        Store::open(&vault.folder)
            .unwrap()
            .write("item", b"legacy")
            .unwrap();
        assert!(vault.load("item").is_err());
        assert!(vault.store("item", &"replacement".into()).is_err());
        assert!(vault.remove("item").is_err());
        assert!(!down.load(Ordering::Relaxed));
        assert!(!vault.folder.join(".master").exists());
        assert_eq!(std::fs::read(vault.folder.join("item")).unwrap(), b"legacy");
    }

    #[derive(Debug)]
    struct Broken;

    impl Vault for Broken {
        fn store(&self, _: &str, _: &SecretString) -> Result<(), VaultError> {
            Err(VaultError("no secret service".into()))
        }

        fn load(&self, _: &str) -> Result<Option<SecretString>, VaultError> {
            Err(VaultError("no secret service".into()))
        }

        fn remove(&self, _: &str) -> Result<(), VaultError> {
            Err(VaultError("no secret service".into()))
        }
    }

    #[test]
    fn a_failing_keyring_reads_as_empty_and_secrets_fall_back_to_the_file() {
        let data = tempfile::tempdir().unwrap();
        let vault = DeviceVault::with_keyring(data.path(), Box::new(Broken), fresh());
        assert!(vault.load("token").unwrap().is_none());
        vault.store("token", &SecretString::from("s3cret")).unwrap();
        assert_eq!(
            vault.load("token").unwrap().unwrap().expose_secret(),
            "s3cret"
        );
        vault.remove("token").unwrap();
        assert!(vault.load("token").unwrap().is_none());
    }

    #[derive(Debug, Default)]
    struct Memory {
        secrets: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl Vault for std::sync::Arc<Memory> {
        fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.secrets
                .lock()
                .unwrap()
                .insert(name.to_owned(), secret.expose_secret().to_owned());
            Ok(())
        }

        fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self
                .secrets
                .lock()
                .unwrap()
                .get(name)
                .map(|secret| SecretString::from(secret.clone())))
        }

        fn remove(&self, name: &str) -> Result<(), VaultError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.secrets.lock().unwrap().remove(name);
            Ok(())
        }
    }

    #[derive(Debug, Default)]
    struct Counting(std::sync::atomic::AtomicUsize);

    impl Vault for std::sync::Arc<Counting> {
        fn store(&self, _: &str, _: &SecretString) -> Result<(), VaultError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(VaultError("no secret service".into()))
        }

        fn load(&self, _: &str) -> Result<Option<SecretString>, VaultError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(VaultError("no secret service".into()))
        }

        fn remove(&self, _: &str) -> Result<(), VaultError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(VaultError("no secret service".into()))
        }
    }

    fn fresh() -> &'static std::sync::atomic::AtomicBool {
        Box::leak(Box::new(std::sync::atomic::AtomicBool::new(false)))
    }

    #[test]
    fn two_data_folders_keep_separate_keyring_secrets() {
        let keyring = std::sync::Arc::new(Memory::default());
        let [first, second] = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let one = DeviceVault::with_keyring(first.path(), Box::new(keyring.clone()), fresh());
        let two = DeviceVault::with_keyring(second.path(), Box::new(keyring.clone()), fresh());
        one.store("device", &SecretString::from("one")).unwrap();
        two.store("device", &SecretString::from("two")).unwrap();
        assert_eq!(one.load("device").unwrap().unwrap().expose_secret(), "one");
        assert_eq!(two.load("device").unwrap().unwrap().expose_secret(), "two");
        assert_eq!(keyring.secrets.lock().unwrap().len(), 2);
        assert!(!keyring.secrets.lock().unwrap().contains_key("device"));
        one.remove("device").unwrap();
        assert!(one.load("device").unwrap().is_none());
        assert_eq!(two.load("device").unwrap().unwrap().expose_secret(), "two");
    }

    #[test]
    fn a_keyring_failure_is_not_retried_in_the_same_process() {
        let keyring = std::sync::Arc::new(Counting::default());
        let data = tempfile::tempdir().unwrap();
        let down = fresh();
        let vault = DeviceVault::with_keyring(data.path(), Box::new(keyring.clone()), down);
        vault.store("token", &SecretString::from("s3cret")).unwrap();
        let again = DeviceVault::with_keyring(data.path(), Box::new(keyring.clone()), down);
        assert_eq!(
            again.load("token").unwrap().unwrap().expose_secret(),
            "s3cret"
        );
        again.remove("token").unwrap();
        assert!(again.load("token").unwrap().is_none());
        assert_eq!(keyring.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
    #[cfg(unix)]
    #[test]
    fn migration_seals_before_disclosure_and_survives_restart() {
        use std::os::unix::fs::PermissionsExt;
        let data = tempfile::tempdir().unwrap();
        let make = || DeviceVault::with_keyring(data.path(), Box::new(Broken), fresh());
        let vault = make();
        let legacy = vault.folder.join("token");
        let secret = "rotating-canary-legacy";
        Store::open(&vault.folder)
            .unwrap()
            .write("token", secret.as_bytes())
            .unwrap();
        assert_eq!(
            vault.load("token").unwrap().unwrap().expose_secret(),
            secret
        );
        assert!(!legacy.exists());
        let sealed = vault.folder.join(".sealed-token");
        let first = std::fs::read(&sealed).unwrap();
        assert!(!first.windows(secret.len()).any(|w| w == secret.as_bytes()));
        assert_eq!(
            vault.folder.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        for path in [&sealed, &vault.folder.join(".master")] {
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        let restarted = make();
        assert_eq!(
            restarted.load("token").unwrap().unwrap().expose_secret(),
            secret
        );
        restarted.store("token", &secret.into()).unwrap();
        assert_ne!(first, std::fs::read(sealed).unwrap());
        restarted.remove("token").unwrap();
        assert!(!make().contains("token").unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn tamper_and_record_swaps_never_fall_through_to_other_sources() {
        let data = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let vault = DeviceVault::with_keyring(data.path(), Box::new(Broken), fresh());
        vault.store("one", &"first".into()).unwrap();
        vault.store("two", &"second".into()).unwrap();
        let path = vault.folder.join(".sealed-one");
        let original = std::fs::read(&path).unwrap();
        let keyring = std::sync::Arc::new(Memory::default());
        keyring.store(&vault.entry("one"), &"stale".into()).unwrap();
        let recovered = DeviceVault::with_keyring(data.path(), Box::new(keyring), fresh());
        let copied = DeviceVault::with_keyring(other.path(), Box::new(Broken), fresh());
        std::fs::create_dir(&copied.folder).unwrap();
        for file in [".master", ".sealed-one"] {
            std::fs::copy(vault.folder.join(file), copied.folder.join(file)).unwrap();
        }
        assert!(copied.load("one").is_err());
        std::fs::write(vault.folder.join(".sealed-two"), &original).unwrap();
        assert!(vault.load("two").is_err());
        Store::open(&vault.folder)
            .unwrap()
            .write("one", b"legacy")
            .unwrap();
        for index in [0, 15, 48, original.len() - 1] {
            let mut bytes = original.clone();
            bytes[index] ^= 1;
            std::fs::write(&path, bytes).unwrap();
            assert!(recovered.load("one").is_err());
            assert!(recovered.store("one", &"replacement".into()).is_err());
            assert!(recovered.remove("one").is_err());
        }
        std::fs::write(&path, b"downgrade").unwrap();
        assert!(vault.load("one").is_err());
        std::fs::write(&path, original).unwrap();
        std::fs::remove_file(vault.folder.join(".master")).unwrap();
        assert!(vault.load("one").is_err());
        assert!(!vault.folder.join(".master").exists());
    }

    #[cfg(unix)]
    #[test]
    fn native_rotation_and_offline_removal_never_revive_stale_values() {
        let data = tempfile::tempdir().unwrap();
        let ring = std::sync::Arc::new(Memory::default());
        let native = DeviceVault::with_keyring(data.path(), Box::new(ring.clone()), fresh());
        let offline = DeviceVault::with_keyring(data.path(), Box::new(Broken), fresh());
        native.store("key", &"old".into()).unwrap();
        assert!(!native.folder.join(".master").exists());
        offline.store("key", &"new".into()).unwrap();
        assert_eq!(native.load("key").unwrap().unwrap().expose_secret(), "new");
        offline.remove("key").unwrap();
        assert!(!native.contains("key").unwrap());
        native.store("key", &"fresh".into()).unwrap();
        assert!(!offline.contains("key").unwrap());
        assert_eq!(
            native.load("key").unwrap().unwrap().expose_secret(),
            "fresh"
        );
        native.remove("key").unwrap();
        assert!(ring.secrets.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn refuse_redirected_storage_and_invalid_inputs() {
        use std::{fs, os::unix::fs::symlink};
        let data = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let vault = DeviceVault::with_keyring(data.path(), Box::new(Broken), fresh());
        for name in ["../bad", "", ".master", ".sealed-key", "a/b"] {
            assert!(vault.store(name, &"canary".into()).is_err());
        }
        for secret in [" ", "bad\0value", &"x".repeat(65537)] {
            assert!(vault.store("key", &secret.into()).is_err());
        }
        symlink(outside.path(), &vault.folder).unwrap();
        assert!(vault.store("key", &"canary".into()).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        fs::remove_file(&vault.folder).unwrap();
        vault.store("key", &"canary".into()).unwrap();
        let target = outside.path().join("outside");
        fs::write(&target, "untouched").unwrap();
        for name in ["key", ".sealed-key", ".master"] {
            let path = vault.folder.join(name);
            let saved = vault.folder.join("saved");
            if path.exists() {
                fs::rename(&path, &saved).unwrap();
            }
            symlink(&target, &path).unwrap();
            assert!(vault.load("key").is_err());
            assert!(vault.store("key", &"replace".into()).is_err());
            assert!(vault.remove("key").is_err());
            fs::remove_file(&path).unwrap();
            if saved.exists() {
                fs::rename(&saved, path).unwrap();
            }
        }
        assert_eq!(fs::read_to_string(target).unwrap(), "untouched");
    }
}
