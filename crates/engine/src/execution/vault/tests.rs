use super::super::spill::{KEY_NAME, device_key};
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(target_os = "linux")]
#[test]
fn platform_failures_are_never_equivalent_to_no_service() {
    for error in [
        keyring::Error::PlatformFailure(Box::new(secret_service::Error::Zbus(
            zbus::Error::InputOutput(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
        ))),
        keyring::Error::NoDefaultStore,
        keyring::Error::PlatformFailure("transient".into()),
        keyring::Error::NoStorageAccess("locked".into()),
    ] {
        assert_ne!(connection_error(error).0, OFFLINE);
    }
}

#[test]
fn uncertain_reads_wait_and_retry_without_rotating_the_spill_key() {
    let data = tempfile::tempdir().unwrap();
    let ring = Arc::new(Memory::default());
    let make = || DeviceVault::with_keyring(data.path(), Box::new(ring.clone()));
    let vault = make();
    let key = device_key(&vault, true).unwrap();
    ring.fail.store(true, Ordering::SeqCst);
    let program = data.path().join("must-not-launch");
    let grant = ChildGrant {
        program: &program,
        args: &[],
        variable: "TOKEN",
        reference: KEY_NAME,
    };
    for locked in [
        &vault,
        &make(),
        &DeviceVault::with_keyring(data.path(), Box::new(Broken)),
    ] {
        assert!(locked.contains(KEY_NAME).is_err());
        assert!(device_key(locked, true).is_err());
        assert!(locked.remove(KEY_NAME).is_err());
        assert!(matches!(
            grant.run(locked, grant.program, &[]),
            Err(LaunchError::WaitingForVault)
        ));
    }
    assert!(!vault.folder.join(".master").exists());
    ring.fail.store(false, Ordering::SeqCst);
    assert_eq!(device_key(&vault, false).unwrap(), key);
    assert_eq!(device_key(&make(), true).unwrap(), key);
}

#[test]
fn concurrent_instances_create_one_key() {
    let data = tempfile::tempdir().unwrap();
    let ring = Arc::new(Memory::default());
    let start = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    let vault = DeviceVault::with_keyring(data.path(), Box::new(ring.clone()));
                    start.wait();
                    device_key(&vault, true).unwrap()
                })
            })
            .collect();
        let keys: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        assert!(keys.iter().all(|key| key == &keys[0]));
    });
    assert_eq!(ring.calls.load(Ordering::SeqCst), 9);
}

#[test]
fn corrupt_or_lost_spill_key_never_replaced() {
    let data = tempfile::tempdir().unwrap();
    let ring = Arc::new(Memory::default());
    let vault = DeviceVault::with_keyring(data.path(), Box::new(ring.clone()));
    ring.store(&vault.entry(KEY_NAME), &"malformed".into())
        .unwrap();
    assert!(device_key(&vault, true).is_err());
    assert_eq!(
        vault.load(KEY_NAME).unwrap().unwrap().expose_secret(),
        "malformed"
    );
    ring.remove(&vault.entry(KEY_NAME)).unwrap();
    assert!(device_key(&vault, true).is_err());
    assert!(vault.contains(KEY_NAME).is_err());
    std::fs::remove_file(vault.folder.join(format!(".source-{KEY_NAME}"))).unwrap();
    std::fs::create_dir(data.path().join("system1-spills")).unwrap();
    let offline = DeviceVault::with_keyring(data.path(), Box::new(Broken));
    assert!(device_key(&offline, true).is_err());
    assert!(device_key(&vault, true).is_err());
    assert!(ring.secrets.lock().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn missing_sealed_file_never_revives_native_value() {
    let data = tempfile::tempdir().unwrap();
    let offline = DeviceVault::with_keyring(data.path(), Box::new(Broken));
    let key = device_key(&offline, true).unwrap();
    let ring = Arc::new(Memory::default());
    let recovered = DeviceVault::with_keyring(data.path(), Box::new(ring.clone()));
    ring.store(&offline.entry(KEY_NAME), &"stale".into())
        .unwrap();
    assert_eq!(device_key(&recovered, true).unwrap(), key);
    ring.fail.store(true, Ordering::SeqCst);
    assert!(recovered.remove(KEY_NAME).is_err());
    assert!(recovered.store(KEY_NAME, &"replacement".into()).is_err());
    assert_eq!(device_key(&offline, false).unwrap(), key);
    ring.fail.store(false, Ordering::SeqCst);
    std::fs::remove_file(offline.folder.join(format!(".sealed-{KEY_NAME}"))).unwrap();
    assert!(recovered.contains(KEY_NAME).is_err());
    assert!(device_key(&recovered, true).is_err());
}

#[cfg(unix)]
#[test]
fn interrupted_native_commit_does_not_resurrect_sealed_copy() {
    let data = tempfile::tempdir().unwrap();
    let ring = Arc::new(Memory::default());
    let vault = DeviceVault::with_keyring(data.path(), Box::new(ring.clone()));
    let offline = DeviceVault::with_keyring(data.path(), Box::new(Broken));
    offline.store("token", &"old".into()).unwrap();
    ring.store(&vault.entry("token"), &"current".into())
        .unwrap();
    vault.storage("token").unwrap().mark_native().unwrap();
    assert!(offline.load("token").is_err());
    assert!(!vault.folder.join(".sealed-token").exists());
    assert_eq!(
        vault.load("token").unwrap().unwrap().expose_secret(),
        "current"
    );
}

#[test]
fn migrate_only_after_confirmed_absence_and_preserve_conflicting_values() {
    let data = tempfile::tempdir().unwrap();
    let ring = Arc::new(Memory::default());
    let vault = DeviceVault::with_keyring(data.path(), Box::new(ring.clone()));
    let offline = DeviceVault::with_keyring(data.path(), Box::new(Broken));
    for name in ["migrate", "conflict"] {
        Store::open(&vault.folder)
            .unwrap()
            .write(name, b"legacy")
            .unwrap();
        assert!(offline.load(name).is_err());
        assert!(offline.contains(name).is_err());
        assert!(offline.remove(name).is_err());
    }
    assert_eq!(
        vault.load("migrate").unwrap().unwrap().expose_secret(),
        "legacy"
    );
    assert!(!vault.folder.join("migrate").exists());
    ring.store(&vault.entry("conflict"), &"current".into())
        .unwrap();
    assert!(vault.load("conflict").is_err());
    assert!(vault.contains("conflict").is_err());
    assert_eq!(
        ring.load(&vault.entry("conflict"))
            .unwrap()
            .unwrap()
            .expose_secret(),
        "current"
    );
    assert_eq!(
        std::fs::read(vault.folder.join("conflict")).unwrap(),
        b"legacy"
    );
    ring.remove(&vault.entry("conflict")).unwrap();
    assert!(vault.load("conflict").is_err());
    vault.remove("conflict").unwrap();
    assert!(!vault.folder.join("conflict").exists());
}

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
    let vault = DeviceVault::with_keyring(data.path(), Box::new(Locked));
    Store::open(&vault.folder)
        .unwrap()
        .write("item", b"legacy")
        .unwrap();
    assert!(vault.load("item").is_err());
    assert!(vault.store("item", &"replacement".into()).is_err());
    assert!(vault.remove("item").is_err());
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
fn fresh_profile_without_service_has_no_credential() {
    let data = tempfile::tempdir().unwrap();
    let vault = DeviceVault::with_keyring(data.path(), Box::new(Broken));
    assert!(vault.load("token").unwrap().is_none());
    assert!(!vault.contains("token").unwrap());
    assert!(!vault.folder.join(".master").exists());
}

#[cfg(unix)]
#[test]
fn fresh_headless_profile_seals_and_removes_a_credential() {
    let data = tempfile::tempdir().unwrap();
    let vault = DeviceVault::with_keyring(data.path(), Box::new(Broken));
    vault.store("token", &SecretString::from("s3cret")).unwrap();
    assert_eq!(
        vault.load("token").unwrap().unwrap().expose_secret(),
        "s3cret"
    );
    vault.remove("token").unwrap();
    assert!(vault.load("token").unwrap().is_none());
}

#[derive(Debug, Default)]
pub(super) struct Memory {
    pub(super) fail: AtomicBool,
    secrets: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
    calls: std::sync::atomic::AtomicUsize,
}

impl Vault for std::sync::Arc<Memory> {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(unavailable(()));
        }
        self.secrets
            .lock()
            .unwrap()
            .insert(name.to_owned(), secret.expose_secret().to_owned());
        Ok(())
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(unavailable(()));
        }
        Ok(self
            .secrets
            .lock()
            .unwrap()
            .get(name)
            .map(|secret| SecretString::from(secret.clone())))
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(unavailable(()));
        }
        self.secrets.lock().unwrap().remove(name);
        Ok(())
    }
}

#[test]
fn two_data_folders_keep_separate_keyring_secrets() {
    let keyring = std::sync::Arc::new(Memory::default());
    let [first, second] = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let one = DeviceVault::with_keyring(first.path(), Box::new(keyring.clone()));
    let two = DeviceVault::with_keyring(second.path(), Box::new(keyring.clone()));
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

#[cfg(unix)]
#[test]
fn headless_write_seals_before_disclosure_and_survives_restart() {
    use std::os::unix::fs::PermissionsExt;
    let data = tempfile::tempdir().unwrap();
    let make = || DeviceVault::with_keyring(data.path(), Box::new(Broken));
    let vault = make();
    let legacy = vault.folder.join("token");
    let secret = "rotating-canary-legacy";
    vault.store("token", &secret.into()).unwrap();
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
    let vault = DeviceVault::with_keyring(data.path(), Box::new(Broken));
    vault.store("one", &"first".into()).unwrap();
    vault.store("two", &"second".into()).unwrap();
    let path = vault.folder.join(".sealed-one");
    let original = std::fs::read(&path).unwrap();
    let keyring = std::sync::Arc::new(Memory::default());
    keyring.store(&vault.entry("one"), &"stale".into()).unwrap();
    let recovered = DeviceVault::with_keyring(data.path(), Box::new(keyring));
    let copied = DeviceVault::with_keyring(other.path(), Box::new(Broken));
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
    let native = DeviceVault::with_keyring(data.path(), Box::new(ring.clone()));
    let offline = DeviceVault::with_keyring(data.path(), Box::new(Broken));
    ring.store(&native.entry("key"), &"old".into()).unwrap();
    assert!(!native.folder.join(".master").exists());
    offline.store("key", &"new".into()).unwrap();
    assert_eq!(native.load("key").unwrap().unwrap().expose_secret(), "new");
    offline.remove("key").unwrap();
    assert!(!native.contains("key").unwrap());
    native.store("key", &"fresh".into()).unwrap();
    assert!(offline.contains("key").is_err());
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
    let vault = DeviceVault::with_keyring(data.path(), Box::new(Broken));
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
