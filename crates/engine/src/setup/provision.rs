use std::{
    fs::{self, File},
    io,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::{ConsentKind, HoldReason, SetupError, SetupGrants, sha256_bytes};

pub trait HostPackageManager {
    fn installed(&self, name: &str) -> Option<String>;
    fn install(&mut self, name: &str, version: &str) -> Result<(), SetupError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledArtifact {
    pub relative_path: PathBuf,
    pub path: PathBuf,
    pub sha256: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProvisionOutcome {
    Applied,
    AlreadyInstalled,
    Held(HoldReason),
}

fn is_single_name(part: &str) -> bool {
    let mut components = Path::new(part).components();
    matches!(components.next(), Some(Component::Normal(only)) if only == part)
        && components.next().is_none()
}

pub fn validate_relative_path(relative: &Path) -> Result<(), SetupError> {
    let mut count = 0usize;
    for component in relative.components() {
        match component {
            Component::Normal(_) => count += 1,
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(SetupError::PathEscape(relative.display().to_string()));
            }
        }
    }
    if count == 0 {
        return Err(SetupError::PathEscape(relative.display().to_string()));
    }
    Ok(())
}

pub fn ensure_inside_workspace(workspace: &Path, relative: &Path) -> Result<PathBuf, SetupError> {
    validate_relative_path(relative)?;
    let root = workspace.canonicalize()?;
    let mut current = root.clone();

    for component in relative.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(SetupError::PathEscape(relative.display().to_string()));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }

    if let Some(parent) = current.parent()
        && parent.exists()
    {
        let canonical_parent = parent.canonicalize()?;
        if !canonical_parent.starts_with(&root) {
            return Err(SetupError::PathEscape(relative.display().to_string()));
        }
    }

    Ok(current)
}

pub(crate) fn ensure_dir_inside_workspace(
    workspace: &Path,
    relative_dir: &Path,
) -> Result<PathBuf, SetupError> {
    validate_relative_path(relative_dir)?;
    let root = workspace.canonicalize()?;
    let mut current = root.clone();

    for component in relative_dir.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(SetupError::PathEscape(relative_dir.display().to_string()));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&current)?;
            }
            Err(error) => return Err(error.into()),
        }
    }

    let canonical = current.canonicalize()?;
    if !canonical.starts_with(&root) {
        return Err(SetupError::PathEscape(relative_dir.display().to_string()));
    }
    Ok(canonical)
}

#[cfg(unix)]
pub(crate) fn set_executable(file: &File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    file.set_permissions(fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn set_executable(_file: &File) -> io::Result<()> {
    Ok(())
}

pub(crate) fn write_atomic_in_workspace(
    workspace: &Path,
    relative: &Path,
    content: &[u8],
    executable: bool,
) -> Result<PathBuf, SetupError> {
    let _ = ensure_inside_workspace(workspace, relative)?;
    if let Some(rel_parent) = relative.parent().filter(|p| !p.as_os_str().is_empty()) {
        ensure_dir_inside_workspace(workspace, rel_parent)?;
    }
    let staging = ensure_dir_inside_workspace(workspace, Path::new(".orbist/staging"))?;
    let mut staged = NamedTempFile::new_in(&staging)?;
    io::Write::write_all(&mut staged, content)?;
    if executable {
        set_executable(staged.as_file())?;
    }
    staged.as_file().sync_all()?;
    let target = ensure_inside_workspace(workspace, relative)?;
    staged.persist(&target).map_err(|failed| failed.error)?;
    Ok(target)
}

pub fn provision_local_tool(
    workspace: &Path,
    name: &str,
    version: &str,
    expected_sha256: [u8; 32],
    content: &[u8],
) -> Result<InstalledArtifact, SetupError> {
    if !is_single_name(name) || !is_single_name(version) {
        return Err(SetupError::PathEscape(format!("{name}-{version}")));
    }
    let relative_path = PathBuf::from(format!(".orbist/tools/{name}-{version}"));
    let target = ensure_inside_workspace(workspace, &relative_path)?;

    if fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_file()) {
        let existing = fs::read(&target)?;
        if sha256_bytes(&existing) == expected_sha256 {
            return Ok(InstalledArtifact {
                relative_path,
                path: target,
                sha256: expected_sha256,
            });
        }
    }

    if sha256_bytes(content) != expected_sha256 {
        return Err(SetupError::DigestMismatch);
    }

    let path = write_atomic_in_workspace(workspace, &relative_path, content, true)?;
    Ok(InstalledArtifact {
        relative_path,
        path,
        sha256: expected_sha256,
    })
}

pub fn provision_host_package(
    step_id: &str,
    name: &str,
    version: &str,
    grants: &SetupGrants,
    host: &mut impl HostPackageManager,
) -> Result<ProvisionOutcome, SetupError> {
    if !grants.has_consent(step_id, ConsentKind::SystemPrivilege) {
        return Ok(ProvisionOutcome::Held(HoldReason::ConsentRequired(
            ConsentKind::SystemPrivilege,
        )));
    }
    if host.installed(name).as_deref() == Some(version) {
        return Ok(ProvisionOutcome::AlreadyInstalled);
    }
    host.install(name, version)?;
    Ok(ProvisionOutcome::Applied)
}
