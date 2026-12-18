use std::{
    ffi::OsString,
    fmt::Write as _,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use orbist_domain::projects::ProjectId;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::Refusal;
use sha2::{Digest, Sha256};
use tempfile::{NamedTempFile, TempPath};

use crate::journal;

const SPECS: [&str; 3] = ["docs/spec.md", "docs/product.md", "SPEC.md"];
const CRITERIA: [&str; 2] = ["docs/acceptance.md", "ACCEPTANCE.md"];
const SHARED: &str = "AGENTS.md";
const OPEN: &str = "<!-- orbist:shared -->";
const CLOSE: &str = "<!-- /orbist:shared -->";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub spec: PathBuf,
    pub criteria: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum SpecError {
    #[error("the file changed since this update was prepared")]
    Conflict,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn existing(folder: &Path, candidates: &[&str]) -> PathBuf {
    let found = candidates
        .iter()
        .map(|candidate| folder.join(candidate))
        .find(|path| path.is_file());
    found.unwrap_or_else(|| folder.join(candidates[0]))
}

#[must_use]
pub fn layout(folder: &Path) -> Layout {
    Layout {
        spec: existing(folder, &SPECS),
        criteria: existing(folder, &CRITERIA),
    }
}

fn maintenance_key(project: ProjectId) -> String {
    format!("maintenance/{}", project.0)
}

fn spec_location_key(project: ProjectId) -> String {
    orbist_trace::skip!("Pure key helper for configured spec location");
    format!("spec-location/{}", project.0)
}

fn private_key(project: ProjectId) -> String {
    format!("private-instructions/{}", project.0)
}

pub fn spec_location(
    home: &Coordinator,
    project: ProjectId,
) -> Result<Option<String>, ReplicaError> {
    orbist_trace::skip!("Read-only configured spec location lookup");
    Ok(journal::get::<String>(home, &spec_location_key(project))?
        .filter(|path| !path.trim().is_empty()))
}

pub fn set_spec_location(
    home: &mut Coordinator,
    project: ProjectId,
    location: &str,
) -> Result<(), SpecError> {
    let trimmed = location.trim();
    if trimmed.is_empty() {
        home.commit_with(None, &[journal::delete(spec_location_key(project))])?;
        orbist_trace::event!("spec.location_cleared", "project": project.0);
        return Ok(());
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute()
        || !candidate
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(SpecError::Refused(Refusal::OutOfScope));
    }
    save(home, spec_location_key(project), &trimmed)?;
    orbist_trace::event!("spec.location_set", "project": project.0);
    Ok(())
}

pub fn project_layout(
    home: &Coordinator,
    project: ProjectId,
    folder: &Path,
) -> Result<Layout, ReplicaError> {
    orbist_trace::skip!("Read-only spec layout resolution");
    let base = layout(folder);
    if let Some(configured) = spec_location(home, project)? {
        Ok(Layout {
            spec: folder.join(configured),
            criteria: base.criteria,
        })
    } else {
        Ok(base)
    }
}

fn save<V: serde::Serialize>(
    home: &mut Coordinator,
    key: String,
    value: &V,
) -> Result<(), SpecError> {
    Ok(home.commit_with(None, &[journal::put(key, value)?])?)
}

pub fn maintenance(home: &Coordinator, project: ProjectId) -> Result<bool, ReplicaError> {
    Ok(journal::get(home, &maintenance_key(project))?.unwrap_or(true))
}

pub fn set_maintenance(
    home: &mut Coordinator,
    project: ProjectId,
    enabled: bool,
) -> Result<(), SpecError> {
    save(home, maintenance_key(project), &enabled)
}

fn read(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        other => other,
    }
}

fn stage(path: &Path, content: &str) -> io::Result<NamedTempFile> {
    let parent = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let mut staged = builder.tempfile_in(parent)?;
    staged.write_all(content.as_bytes())?;
    match fs::metadata(path) {
        Ok(existing) => staged.as_file().set_permissions(existing.permissions())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    staged.as_file().sync_all()?;
    Ok(staged)
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
fn exchange(left: &Path, right: &Path) -> io::Result<bool> {
    use rustix::{
        fs::{CWD, RenameFlags, renameat_with},
        io::Errno,
    };
    match renameat_with(CWD, left, CWD, right, RenameFlags::EXCHANGE) {
        Ok(()) => Ok(true),
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
#[allow(clippy::unnecessary_wraps)]
fn exchange(_left: &Path, _right: &Path) -> io::Result<bool> {
    Ok(false)
}

fn unchanged(path: &Path, base: &str) -> io::Result<bool> {
    Ok(spec_digest(&read(path)?) == base)
}

fn create(staged: NamedTempFile, path: &Path) -> Result<(), SpecError> {
    match staged.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(failed) if failed.error.kind() == io::ErrorKind::AlreadyExists => {
            Err(SpecError::Conflict)
        }
        Err(failed) => Err(failed.error.into()),
    }
}

fn restore(staged: NamedTempFile, path: &Path, content: &str) -> io::Result<()> {
    let restored = exchange(staged.path(), path);
    if restored.is_err() || !unchanged(staged.path(), &spec_digest(content))? {
        staged.keep().map_err(|failed| failed.error)?;
    }
    restored.map(drop)
}

fn displaced_name(path: &Path) -> OsString {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(".displaced");
    name
}

fn displace(path: &Path) -> io::Result<PathBuf> {
    let displaced = path.with_file_name(displaced_name(path));
    fs::rename(path, &displaced)?;
    Ok(displaced)
}

fn set_aside(displaced: &Path, path: &Path) -> io::Result<()> {
    let spare = tempfile::Builder::new()
        .prefix(&displaced_name(path))
        .tempfile_in(path.parent().unwrap_or(Path::new(".")))?
        .into_temp_path()
        .keep()
        .map_err(|failed| failed.error)?;
    fs::rename(displaced, spare)
}

fn put_back(displaced: &Path, path: &Path) -> io::Result<()> {
    let Err(failed) = TempPath::try_from_path(displaced)?.persist_noclobber(path) else {
        return Ok(());
    };
    let kept = failed.path.keep().map_err(|failed| failed.error)?;
    match failed.error.kind() {
        io::ErrorKind::AlreadyExists => set_aside(&kept, path),
        io::ErrorKind::NotFound => Ok(()),
        _ => Err(failed.error),
    }
}

fn recover(path: &Path) -> io::Result<()> {
    let displaced = path.with_file_name(displaced_name(path));
    if path.try_exists()? || !displaced.try_exists()? {
        return Ok(());
    }
    put_back(&displaced, path)
}

fn current(path: &Path) -> io::Result<String> {
    recover(path)?;
    read(path)
}

fn install(
    staged: NamedTempFile,
    displaced: &Path,
    path: &Path,
    base: &str,
) -> Result<(), SpecError> {
    if !unchanged(displaced, base).unwrap_or(false) {
        put_back(displaced, path)?;
        return Err(SpecError::Conflict);
    }
    let outcome = create(staged, path);
    match &outcome {
        Ok(()) | Err(SpecError::Conflict) => {
            let _leftover = fs::remove_file(displaced).is_err();
        }
        Err(_) => put_back(displaced, path)?,
    }
    outcome
}

pub fn replace_spec(path: &Path, base: &str, content: &str) -> Result<(), SpecError> {
    recover(path)?;
    let staged = stage(path, content)?;
    if !path.try_exists()? {
        return if base == spec_digest("") {
            create(staged, path)
        } else {
            Err(SpecError::Conflict)
        };
    }
    if exchange(staged.path(), path)? {
        if unchanged(staged.path(), base).unwrap_or(false) {
            return Ok(());
        }
        restore(staged, path, content)?;
        return Err(SpecError::Conflict);
    }
    let displaced = displace(path)?;
    install(staged, &displaced, path, base)
}

#[must_use]
pub fn spec_digest(content: &str) -> String {
    content_digest(content.as_bytes())
}

pub(super) fn content_digest(content: &[u8]) -> String {
    Sha256::digest(content)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _infallible = write!(hex, "{byte:02x}").is_ok();
            hex
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Published {
    Written,
    Already,
}

pub fn publish_spec(
    home: &mut Coordinator,
    update: &str,
    file: &Path,
    base: &str,
    content: &str,
) -> Result<Published, SpecError> {
    let receipt = format!("spec-published/{update}");
    let wanted = spec_digest(content);
    if journal::get::<String>(home, &receipt)?.is_some_and(|done| done == wanted) {
        return Ok(Published::Already);
    }
    let found = spec_digest(&current(file)?);
    let outcome = if found == wanted {
        Published::Already
    } else {
        if found != base {
            return Err(SpecError::Conflict);
        }
        replace_spec(file, base, content)?;
        Published::Written
    };
    save(home, receipt, &wanted)?;
    Ok(outcome)
}

pub fn record_outcome(
    home: &mut Coordinator,
    project: ProjectId,
    folder: &Path,
    note: &str,
) -> Result<Vec<PathBuf>, SpecError> {
    orbist_trace::skip!("Delegates to project_layout and publish_project_outcome");
    let update = format!("outcome-{}-{}", project.0, content_digest(note.as_bytes()));
    publish_project_outcome(home, project, folder, &update, note)
}

pub fn publish_project_outcome(
    home: &mut Coordinator,
    project: ProjectId,
    folder: &Path,
    update: &str,
    note: &str,
) -> Result<Vec<PathBuf>, SpecError> {
    if !maintenance(home, project)? {
        return Ok(Vec::new());
    }
    let spec = project_layout(home, project, folder)?.spec;
    let content = current(&spec)?;
    let base = spec_digest(&content);
    let next = format!("{content}{note}\n");
    let outcome = publish_spec(home, update, &spec, &base, &next)?;
    orbist_trace::event!(
        "spec.outcome_published",
        "project": project.0,
        "written": outcome == Published::Written
    );
    Ok(if outcome == Published::Written {
        vec![spec]
    } else {
        Vec::new()
    })
}

pub fn shared_instructions(folder: &Path) -> io::Result<String> {
    orbist_trace::skip!("Read-only shared instruction block inspection");
    let content = current(&folder.join(SHARED))?;
    Ok(content
        .split_once(OPEN)
        .and_then(|(_, rest)| {
            let (block, _) = rest.split_once(CLOSE)?;
            Some(block.trim_matches('\n').to_owned())
        })
        .unwrap_or_default())
}

fn with_block(content: &str, shared: &str) -> String {
    let block = format!("{OPEN}\n{shared}\n{CLOSE}\n");
    let around = content.split_once(OPEN).and_then(|(before, rest)| {
        let (_, after) = rest.split_once(CLOSE)?;
        Some((before, after.strip_prefix('\n').unwrap_or(after)))
    });
    match around {
        Some((before, after)) => format!("{before}{block}{after}"),
        None => format!("{content}{block}"),
    }
}

pub fn save_instructions(
    home: &mut Coordinator,
    project: ProjectId,
    folder: &Path,
    shared: &str,
    private: &str,
) -> Result<(), SpecError> {
    save(home, private_key(project), &private)?;
    let file = folder.join(SHARED);
    let content = current(&file)?;
    replace_spec(&file, &spec_digest(&content), &with_block(&content, shared))
}

pub fn private_instructions(
    home: &Coordinator,
    project: ProjectId,
) -> Result<Option<String>, ReplicaError> {
    journal::get(home, &private_key(project))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::fs;

    use super::{SpecError, displace, install, replace_spec, spec_digest, stage};

    fn scratch(content: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let spec = folder.path().join("spec.md");
        fs::write(&spec, content).unwrap();
        (folder, spec)
    }

    fn contents(folder: &tempfile::TempDir) -> Vec<String> {
        let mut found: Vec<String> = fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        found.sort();
        found
    }

    fn published(spec: &std::path::Path, base: &str, between: &str) -> Result<(), SpecError> {
        let staged = stage(spec, "published").unwrap();
        let displaced = displace(spec).unwrap();
        if !between.is_empty() {
            fs::write(spec, between).unwrap();
        }
        install(staged, &displaced, spec, &spec_digest(base))
    }

    #[test]
    fn a_displacing_publish_leaves_one_file() {
        let (folder, spec) = scratch("base");
        published(&spec, "base", "").unwrap();
        assert_eq!(contents(&folder), ["published"]);
    }

    #[test]
    fn a_displacing_publish_returns_a_file_it_did_not_expect() {
        let (folder, spec) = scratch("human");
        assert!(matches!(
            published(&spec, "base", ""),
            Err(SpecError::Conflict)
        ));
        assert_eq!(contents(&folder), ["human"]);
    }

    #[test]
    fn a_write_during_a_displacing_publish_is_never_overwritten() {
        let (folder, spec) = scratch("base");
        assert!(matches!(
            published(&spec, "base", "concurrent"),
            Err(SpecError::Conflict)
        ));
        assert_eq!(contents(&folder), ["concurrent"]);

        let (folder, spec) = scratch("human");
        assert!(matches!(
            published(&spec, "base", "concurrent"),
            Err(SpecError::Conflict)
        ));
        assert_eq!(fs::read_to_string(&spec).unwrap(), "concurrent");
        assert_eq!(contents(&folder), ["concurrent", "human"]);
    }

    #[test]
    fn an_interrupted_displacing_publish_recovers_the_file() {
        let (folder, spec) = scratch("base");
        displace(&spec).unwrap();
        replace_spec(&spec, &spec_digest("base"), "published").unwrap();
        assert_eq!(contents(&folder), ["published"]);
    }
}
