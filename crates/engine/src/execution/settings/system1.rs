use super::{Applied, Durable, ReplicaError, Setting, save, setting};
use orbist_system1::{Config, Overrides, Scope, Snapshot, resolve};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u16,
    overrides: Overrides,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid or unsupported System 1 settings")]
    Invalid,
    #[error("System 1 requires an available API token for a configured provider")]
    MissingToken,
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[must_use]
pub fn name(scope: &Scope) -> String {
    match scope {
        Scope::Computer { machine } => format!("system1/{}/{machine}", machine.len()),
        Scope::Project { machine, project } => format!(
            "system1/{}/{machine}/{}/{project}",
            machine.len(),
            project.len()
        ),
    }
}
fn computer(scope: &Scope) -> Scope {
    let (Scope::Computer { machine } | Scope::Project { machine, .. }) = scope;
    Scope::Computer {
        machine: machine.clone(),
    }
}
fn decode(raw: Option<&str>) -> Result<Overrides, Error> {
    let Some(raw) = raw else {
        return Ok(Overrides::default());
    };
    if raw.len() > 8192 {
        return Err(Error::Invalid);
    }
    let doc: Document = serde_json::from_str(raw).map_err(|_| Error::Invalid)?;
    if doc.version != 1 {
        return Err(Error::Invalid);
    }
    resolve(&Config::default(), &doc.overrides).map_err(|_| Error::Invalid)?;
    Ok(doc.overrides)
}
pub(super) fn supported(raw: &str) -> bool {
    decode(Some(raw)).is_ok()
}
pub(super) fn belongs_to(key: &str, machine: &str) -> bool {
    let prefix = name(&Scope::Computer {
        machine: machine.to_owned(),
    });
    key.strip_prefix(&prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}
fn applied(s: &Setting) -> Overrides {
    decode(s.applied.as_ref().map(|a| a.value.as_str())).unwrap_or_default()
}

pub fn read(journal: &impl Durable, scope: &Scope) -> Result<Snapshot, Error> {
    let base = setting(journal, &name(&computer(scope)))?;
    let current = setting(journal, &name(scope))?;
    let config = resolve(&Config::default(), &applied(&base)).map_err(|_| Error::Invalid)?;
    let effective = resolve(&config, &applied(&current)).map_err(|_| Error::Invalid)?;
    Ok(Snapshot {
        scope: scope.clone(),
        revision: current.revision,
        applied_revision: current.applied_revision(),
        computer_revision: base.revision,
        overrides: decode(current.value.as_deref()).unwrap_or_else(|_| applied(&current)),
        effective,
    })
}

pub fn active(journal: &impl Durable, scope: &Scope, data: &Path) -> Option<Snapshot> {
    orbist_trace::skip!("Read-only check whether the system1 snapshot is active");
    let snapshot = read(journal, scope).ok()?;
    crate::execution::provider::available(data, &snapshot.effective).then_some(snapshot)
}

fn validate(
    scope: &Scope,
    base: &Setting,
    overrides: &Overrides,
    data: Option<&Path>,
) -> Result<(), Error> {
    orbist_trace::skip!("Pure validation of a requested settings edit");
    let mut config = Config::default();
    if matches!(scope, Scope::Project { .. }) {
        config = resolve(&config, &applied(base)).map_err(|_| Error::Invalid)?;
    }
    let next = resolve(&config, overrides).map_err(|_| Error::Invalid)?;
    if let Some(data) = data
        && next.enabled
        && !crate::execution::provider::available(data, &next)
    {
        return Err(Error::MissingToken);
    }
    Ok(())
}

pub fn edit(
    journal: &mut impl Durable,
    scope: &Scope,
    revision: u64,
    computer_revision: u64,
    overrides: &Overrides,
    local: Option<&Path>,
) -> Result<Result<Snapshot, Snapshot>, Error> {
    orbist_trace::event!("system1.edit_attempted", "revision": revision, "computer_revision": computer_revision);
    let key = name(scope);
    let mut current = setting(journal, &key)?;
    let base = setting(journal, &name(&computer(scope)))?;
    if current.revision != revision
        || base.revision != computer_revision
        || !current.conflicts.is_empty()
        || !base.conflicts.is_empty()
    {
        return Ok(Err(read(journal, scope)?));
    }
    for s in [&base, &current] {
        decode(s.value.as_deref())?;
        decode(s.applied.as_ref().map(|a| a.value.as_str()))?;
    }
    validate(scope, &base, overrides, local)?;
    let value = serde_json::to_string(&Document {
        version: 1,
        overrides: overrides.clone(),
    })
    .map_err(|_| Error::Invalid)?;
    current.revision = revision.checked_add(1).ok_or(Error::Invalid)?;
    current.value = Some(value.clone());
    if local.is_some() {
        current.applied = Some(Applied {
            name: key.clone(),
            revision: current.revision,
            value,
        });
    }
    save(journal, &key, &current)?;
    Ok(Ok(read(journal, scope)?))
}

fn bank_name(scope: &Scope) -> String {
    format!("{}.json", crate::work::spec_digest(&name(scope)))
}

pub fn index(
    data: &std::path::Path,
    scope: &Scope,
    bank: &orbist_system1::Bank,
) -> std::io::Result<()> {
    use std::io::{ErrorKind, Write};
    bank.validate().map_err(|_| ErrorKind::InvalidData)?;
    let bytes = serde_json::to_vec(bank)?;
    if bytes.len() > 1_048_576 {
        return Err(ErrorKind::InvalidData.into());
    }
    let folder = data.join("skills");
    std::fs::create_dir_all(&folder)?;
    let mut file = tempfile::NamedTempFile::new_in(&folder)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(folder.join(bank_name(scope)))?;
    Ok(())
}

#[must_use]
pub fn bank(data: &std::path::Path, scope: &Scope) -> Option<orbist_system1::Bank> {
    use std::io::Read;
    let path = data.join("skills").join(bank_name(scope));
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut raw = vec![];
    std::fs::File::open(path)
        .ok()?
        .take(1_048_577)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() > 1_048_576 {
        return None;
    }
    let bank: orbist_system1::Bank = serde_json::from_slice(&raw).ok()?;
    bank.validate().ok()?;
    Some(bank)
}

pub fn bind_hook(
    journal: &mut impl Durable,
    scope: &Scope,
    harness: &str,
    session: &str,
) -> Result<bool, ReplicaError> {
    let identity = serde_json::to_string(&(computer(scope), harness, session))?;
    let key = format!("system1-hook/{}", crate::work::spec_digest(&identity));
    if let Some(bound) = crate::journal::read::<Scope>(journal, &key)? {
        return Ok(&bound == scope);
    }
    journal.record(&[crate::journal::put(key, scope)?])?;
    Ok(true)
}

#[must_use]
pub fn supports_claude_output(version: &str) -> bool {
    version
        .split_whitespace()
        .next()
        .and_then(crate::execution::release_version)
        .is_some_and(|v| (v.major, v.minor, v.patch) >= (2, 1, 121))
}

pub fn install(
    journal: &mut impl Durable,
    peer: &orbist_protocol::PeerIdentity,
    scope: &Scope,
    wanted: &Applied,
    data: &Path,
) -> Result<bool, Error> {
    orbist_trace::event!("system1.settings_installed", "node": peer.node_key.0.to_string());
    if wanted.name != name(scope)
        || !belongs_to(&wanted.name, &peer.node_key.0)
        || wanted.revision == 0
    {
        return Err(Error::Invalid);
    }
    let overrides = decode(Some(&wanted.value))?;
    let mut local = scope.clone();
    let (Scope::Computer { machine } | Scope::Project { machine, .. }) = &mut local;
    machine.clone_from(&peer.device_name);
    let key = name(&local);
    let mut current = setting(journal, &key)?;
    if current.revision > wanted.revision || !current.conflicts.is_empty() {
        return Err(Error::Invalid);
    }
    if current.revision == wanted.revision {
        return if current
            .applied
            .as_ref()
            .is_some_and(|a| a.revision == wanted.revision && a.value == wanted.value)
        {
            Ok(false)
        } else {
            Err(Error::Invalid)
        };
    }
    validate(
        &local,
        &setting(journal, &name(&computer(&local)))?,
        &overrides,
        Some(data),
    )?;
    current.revision = wanted.revision;
    current.value = Some(wanted.value.clone());
    current.applied = Some(Applied {
        name: key.clone(),
        ..wanted.clone()
    });
    save(journal, &key, &current)?;
    Ok(true)
}
