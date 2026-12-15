use std::{
    fmt::Debug,
    path::Path,
    process::{Command, ExitStatus},
};

use super::{Scrubbed, Scrubber};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};

const SERVICE: &str = "orbist";

#[derive(Debug, thiserror::Error)]
#[error("the system keyring failed: {0}")]
pub struct VaultError(pub String);

pub trait Vault: Debug + Send + Sync {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError>;

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError>;

    fn remove(&self, name: &str) -> Result<(), VaultError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Keyring;

impl Keyring {
    fn entry(name: &str) -> Result<keyring::Entry, VaultError> {
        keyring::Entry::new(SERVICE, name).map_err(|error| failed(&error))
    }
}

fn failed(error: &keyring::Error) -> VaultError {
    VaultError(error.to_string())
}

impl Vault for Keyring {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        Self::entry(name)?
            .set_password(secret.expose_secret())
            .map_err(|error| failed(&error))
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        match Self::entry(name)?.get_password() {
            Ok(secret) => Ok(Some(SecretString::from(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(failed(&error)),
        }
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(failed(&error)),
        }
    }
}

static KEYRING_DOWN: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
pub struct DeviceVault {
    keyring: Box<dyn Vault>,
    down: &'static AtomicBool,
    folder: std::path::PathBuf,
    scope: String,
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
    ) -> Result<T, VaultError> {
        if self.down.load(Ordering::Relaxed) {
            return Err(VaultError("the system keyring is unavailable".into()));
        }
        call(self.keyring.as_ref()).inspect_err(|_| self.down.store(true, Ordering::Relaxed))
    }

    fn file(&self, name: &str) -> Result<std::path::PathBuf, VaultError> {
        let simple = !name.is_empty()
            && name.len() <= 128
            && !name.starts_with('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if simple {
            Ok(self.folder.join(name))
        } else {
            Err(VaultError("the secret name is not allowed".into()))
        }
    }
}

fn unavailable(error: &std::io::Error) -> VaultError {
    VaultError(error.to_string())
}

impl Vault for DeviceVault {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        let path = self.file(name)?;
        if self
            .keyring(|keyring| keyring.store(&self.entry(name), secret))
            .is_ok()
        {
            return Ok(());
        }
        std::fs::create_dir_all(&self.folder).map_err(|e| unavailable(&e))?;
        let mut file =
            tempfile::NamedTempFile::new_in(&self.folder).map_err(|e| unavailable(&e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| unavailable(&e))?;
        }
        std::io::Write::write_all(&mut file, secret.expose_secret().as_bytes())
            .map_err(|e| unavailable(&e))?;
        file.as_file().sync_all().map_err(|e| unavailable(&e))?;
        file.persist(path).map_err(|e| unavailable(&e.error))?;
        Ok(())
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        let path = self.file(name)?;
        let from_keyring = self.keyring(|keyring| keyring.load(&self.entry(name)));
        if matches!(from_keyring, Ok(Some(_))) {
            return from_keyring;
        }
        match path.symlink_metadata() {
            Ok(meta) if meta.is_file() && meta.len() <= 4096 => std::fs::read_to_string(path)
                .map(|text| Some(SecretString::from(text)))
                .map_err(|e| unavailable(&e)),
            _ => from_keyring.or(Ok(None)),
        }
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        let path = self.file(name)?;
        let from_keyring = self.keyring(|keyring| keyring.remove(&self.entry(name)));
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => from_keyring,
            Err(error) => Err(unavailable(&error)),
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
}
