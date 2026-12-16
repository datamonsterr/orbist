use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use orbist_engine::{
    execution::{Harness, Programs, driver_command},
    work::repository_identity,
};
use orbist_protocol::workload::Profile;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const PROFILES_FILE: &str = "worker-profiles.json";
const MAX_GRANTS: usize = 64;
const MAX_GRANT_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ConfiguredProfile {
    pub folder: PathBuf,
    pub profile: Profile,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ProfileStore {
    version: u32,
    profiles: Vec<ConfiguredProfile>,
}

pub(super) fn harness_for_driver(driver: &str) -> Option<Harness> {
    orbist_trace::skip!(
        "harness_for_driver is a pure decision or conversion and the caller records the outcome"
    );
    match driver {
        "codex" => Some(Harness::Codex),
        "claude" => Some(Harness::Claude),
        "agy" => Some(Harness::Antigravity),
        _ => None,
    }
}

pub(super) fn expected_account(driver: &str) -> String {
    orbist_trace::skip!(
        "expected_account is a pure decision or conversion and the caller records the outcome"
    );
    format!("system-{driver}")
}

fn valid_grant(grant: &str) -> bool {
    orbist_trace::skip!(
        "valid_grant is a pure decision or conversion and the caller records the outcome"
    );
    !grant.is_empty() && grant.len() <= MAX_GRANT_LEN && !grant.chars().any(char::is_control)
}

fn validate_grants(grants: &[String]) -> io::Result<()> {
    orbist_trace::skip!(
        "validate_grants is a pure decision or conversion and the caller records the outcome"
    );
    if grants.len() > MAX_GRANTS || grants.iter().any(|grant| !valid_grant(grant)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid profile grants",
        ));
    }
    Ok(())
}

fn validate_driver_and_account(profile: &Profile) -> io::Result<Harness> {
    orbist_trace::skip!(
        "validate_driver_and_account is a pure decision or conversion and the caller records the outcome"
    );
    let harness = harness_for_driver(&profile.driver).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "driver must be one of codex, claude or agy",
        )
    })?;
    if profile.account != expected_account(&profile.driver) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "account must be an explicit machine-local system-<driver> opt-in",
        ));
    }
    validate_grants(&profile.grants)?;
    Ok(harness)
}

pub(crate) fn configure(directory: &Path, folder: &Path, profile: &Profile) -> io::Result<()> {
    orbist_trace::skip!(
        "Writes worker configuration that can hold account details, so nothing is recorded"
    );
    validate_driver_and_account(profile)?;
    let canonical = fs::canonicalize(folder)?;
    if !canonical.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "project folder must be a directory",
        ));
    }
    let identity = repository_identity(&canonical)?;
    if identity != profile.repository {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "profile repository identity does not match the canonical Git checkout",
        ));
    }
    ensure_private_dir(directory)?;
    let path = directory.join(PROFILES_FILE);
    let mut store = read_json::<ProfileStore>(&path)?.unwrap_or(ProfileStore {
        version: 1,
        profiles: Vec::new(),
    });
    let mut normalized = profile.clone();
    normalized.grants.sort();
    normalized.grants.dedup();
    let entry = ConfiguredProfile {
        folder: canonical,
        profile: normalized,
    };
    if let Some(existing) = store.profiles.iter_mut().find(|item| {
        item.profile.project == entry.profile.project && item.profile.driver == entry.profile.driver
    }) {
        *existing = entry;
    } else {
        store.profiles.push(entry);
    }
    store.version = 1;
    write_json(directory, &path, &store)
}

pub(super) fn load_profiles(directory: &Path) -> io::Result<Vec<ConfiguredProfile>> {
    orbist_trace::skip!(
        "load_profiles is a storage helper and its caller records the resulting transition"
    );
    let path = directory.join(PROFILES_FILE);
    Ok(read_json::<ProfileStore>(&path)?.map_or_default(|store| store.profiles))
}

pub(super) fn authorize_profile(
    directory: &Path,
    profile: &Profile,
) -> io::Result<(PathBuf, Harness)> {
    orbist_trace::skip!(
        "authorize_profile is a pure decision or conversion and the caller records the outcome"
    );
    let harness = validate_driver_and_account(profile)?;
    let configured = load_profiles(directory)?;
    let local = configured
        .into_iter()
        .find(|item| {
            item.profile.project == profile.project && item.profile.driver == profile.driver
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "no approved local profile for this project and driver",
            )
        })?;
    if local.profile.account != profile.account {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "profile account is not approved locally",
        ));
    }
    if local.profile.revision != profile.revision {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "profile revision does not match local approval",
        ));
    }
    if !profile
        .grants
        .iter()
        .all(|grant| local.profile.grants.iter().any(|allowed| allowed == grant))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "order grants exceed local approved grants",
        ));
    }
    let canonical = fs::canonicalize(&local.folder)?;
    if canonical != local.folder || !canonical.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "local repository path changed or is unavailable",
        ));
    }
    let identity = repository_identity(&canonical)?;
    if identity != local.profile.repository || identity != profile.repository {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "local repository identity does not match approved profile",
        ));
    }
    Ok((canonical, harness))
}

pub(super) fn driver_available(programs: &Programs, harness: Harness) -> bool {
    orbist_trace::skip!(
        "driver_available is a pure decision or conversion and the caller records the outcome"
    );
    driver_command(harness).is_some_and(|(program, _)| programs.resolve(program).is_some())
}

pub(super) fn active_profiles(directory: &Path, programs: &Programs) -> io::Result<Vec<Profile>> {
    orbist_trace::skip!("Reads profile names for the current config");
    let mut ready = Vec::new();
    for entry in load_profiles(directory)? {
        let Ok(harness) = validate_driver_and_account(&entry.profile) else {
            continue;
        };
        if !driver_available(programs, harness) {
            continue;
        }
        let Ok(canonical) = fs::canonicalize(&entry.folder) else {
            continue;
        };
        if canonical != entry.folder || !canonical.is_dir() {
            continue;
        }
        if repository_identity(&canonical).ok().as_deref()
            == Some(entry.profile.repository.as_str())
        {
            ready.push(entry.profile);
        }
    }
    Ok(ready)
}

pub(super) fn mask_account(account: &str) -> String {
    orbist_trace::skip!("mask_account is a pure read over its arguments and records nothing");
    if let Some((local, domain)) = account.split_once('@') {
        let prefix: String = local.chars().take(1).collect();
        return format!("{prefix}***@{domain}");
    }
    if account.starts_with("system-")
        && account.len() <= 32
        && account
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return account.to_owned();
    }
    let prefix: String = account.chars().take(3).collect();
    format!("{prefix}***")
}

pub(super) fn permission_summary(grants: &[String]) -> String {
    orbist_trace::skip!("permission_summary is a pure read over its arguments and records nothing");
    if grants.is_empty() {
        return "restricted".to_owned();
    }
    let mut sorted: Vec<&str> = grants.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted.dedup();
    sorted.join(",")
}

pub(super) fn ensure_private_dir(directory: &Path) -> io::Result<()> {
    orbist_trace::skip!(
        "ensure_private_dir is a storage helper and its caller records the resulting transition"
    );
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(directory)
}

pub(super) fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    orbist_trace::skip!(
        "read_json is a storage helper and its caller records the resulting transition"
    );
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn write_json<T: Serialize>(
    directory: &Path,
    target: &Path,
    value: &T,
) -> io::Result<()> {
    orbist_trace::skip!(
        "write_json is a storage helper and its caller records the resulting transition"
    );
    ensure_private_dir(directory)?;
    let encoded = serde_json::to_vec_pretty(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(&encoded)?;
    file.as_file().sync_all()?;
    file.persist(target).map_err(|error| error.error)?;
    Ok(())
}
