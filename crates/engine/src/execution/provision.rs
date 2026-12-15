use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, Copy)]
pub struct Dependency<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub sha256: [u8; 32],
}

#[derive(Debug, thiserror::Error)]
pub enum ProvisionError {
    #[error("the dependency name is not a single file name")]
    Name,
    #[error("the install location leaves the workspace")]
    Outside,
    #[error("the content does not match the pinned digest")]
    Digest,
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn is_file_name(part: &str) -> bool {
    let mut components = Path::new(part).components();
    matches!(components.next(), Some(Component::Normal(only)) if only == part)
        && components.next().is_none()
}

fn file_name(dependency: &Dependency<'_>) -> Result<String, ProvisionError> {
    if !is_file_name(dependency.name) || !is_file_name(dependency.version) {
        return Err(ProvisionError::Name);
    }
    Ok(format!("{}-{}", dependency.name, dependency.version))
}

fn inside(workspace: &Path, directory: &str) -> Result<PathBuf, ProvisionError> {
    let mut path = workspace.canonicalize()?;
    for part in [".orbist", directory] {
        path.push(part);
        match fs::create_dir(&path) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
            _ => {}
        }
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Err(ProvisionError::Outside);
        }
    }
    Ok(path)
}

fn digest(mut content: impl Read) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buffer = [0; 8192];
    loop {
        match content.read(&mut buffer)? {
            0 => return Ok(hasher.finalize().into()),
            read => hasher.update(&buffer[..read]),
        }
    }
}

pub fn provisioned(
    workspace: &Path,
    dependency: &Dependency<'_>,
) -> Result<Option<PathBuf>, ProvisionError> {
    let target = inside(workspace, "tools")?.join(file_name(dependency)?);
    if !fs::symlink_metadata(&target).is_ok_and(|metadata| metadata.is_file()) {
        return Ok(None);
    }
    let matches = digest(File::open(&target)?)? == dependency.sha256;
    Ok(matches.then_some(target))
}

#[cfg(unix)]
fn mark_executable(file: &File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    file.set_permissions(fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn mark_executable(_file: &File) -> io::Result<()> {
    Ok(())
}

pub fn provision(
    workspace: &Path,
    dependency: &Dependency<'_>,
    content: &mut impl Read,
) -> Result<PathBuf, ProvisionError> {
    if let Some(ready) = provisioned(workspace, dependency)? {
        return Ok(ready);
    }
    let target = inside(workspace, "tools")?.join(file_name(dependency)?);
    let mut staged = NamedTempFile::new_in(inside(workspace, "staging")?)?;
    io::copy(content, &mut staged)?;
    if digest(File::open(staged.path())?)? != dependency.sha256 {
        return Err(ProvisionError::Digest);
    }
    mark_executable(staged.as_file())?;
    staged.as_file().sync_all()?;
    staged.persist(&target).map_err(|failed| failed.error)?;
    Ok(target)
}
