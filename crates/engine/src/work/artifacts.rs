use std::{
    fs::{self, File},
    io::{self, Read, Write as _},
    num::NonZeroUsize,
    path::{Component, Path, PathBuf},
};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{PeerIdentity, Refusal};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::spec::content_digest;
use crate::journal;

#[derive(Debug, thiserror::Error)]
pub enum ArtifactError {
    #[error("no artifact was shared for this task")]
    Missing,
    #[error("integrity")]
    Integrity,
    #[error("outside the workspace")]
    Escaped,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Shared {
    root: PathBuf,
    name: String,
    digest: String,
}

fn key(task: &TaskId) -> String {
    format!("artifact/{}", task.0)
}

#[cfg(unix)]
fn open_beneath(root: &Path, relative: &Path) -> io::Result<File> {
    use rustix::fs::{CWD, Mode, OFlags, openat};

    let file = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let directory = file | OFlags::DIRECTORY;
    let mut handle = openat(CWD, root, directory, Mode::empty())?;
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let flags = if parts.peek().is_some() {
            directory
        } else {
            file
        };
        handle = openat(&handle, part.as_os_str(), flags, Mode::empty())?;
    }
    Ok(File::from(handle))
}

#[cfg(not(unix))]
fn open_beneath(root: &Path, relative: &Path) -> io::Result<File> {
    let target = root.join(relative);
    let file = File::open(&target)?;
    if target.canonicalize()? == target {
        Ok(file)
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

pub fn read_confined(root: &Path, name: &str) -> Result<Vec<u8>, ArtifactError> {
    let root = root.canonicalize()?;
    let target = root.join(name).canonicalize()?;
    let relative = target
        .strip_prefix(&root)
        .map_err(|_| ArtifactError::Escaped)?;
    let mut content = Vec::new();
    open_beneath(&root, relative)?.read_to_end(&mut content)?;
    Ok(content)
}

pub fn share_artifact(
    home: &mut Coordinator,
    task: &TaskId,
    root: &Path,
    name: &str,
) -> Result<(), ArtifactError> {
    let shared = Shared {
        root: root.to_owned(),
        name: name.to_owned(),
        digest: content_digest(&read_confined(root, name)?),
    };
    let change = journal::put(key(task), &shared)?;
    Ok(home.commit_with(None, &[change])?)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub digest: String,
    pub chunks: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    Written,
    Already,
}

pub fn snapshot(
    root: &Path,
    name: &str,
    size: NonZeroUsize,
) -> Result<(Manifest, Vec<Vec<u8>>), ArtifactError> {
    let content = read_confined(root, name)?;
    let chunks: Vec<Vec<u8>> = content.chunks(size.get()).map(<[u8]>::to_vec).collect();
    let manifest = Manifest {
        name: name.to_owned(),
        digest: content_digest(&content),
        chunks: chunks.iter().map(|chunk| content_digest(chunk)).collect(),
    };
    Ok((manifest, chunks))
}

fn staged_chunk(staging: &Path, manifest: &Manifest, index: usize) -> PathBuf {
    staging.join(&manifest.digest).join(index.to_string())
}

fn persist(folder: &Path, target: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = NamedTempFile::new_in(folder)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    file.persist(target).map_err(|failed| failed.error)?;
    Ok(())
}

pub fn stage_chunk(
    staging: &Path,
    manifest: &Manifest,
    index: usize,
    bytes: &[u8],
) -> Result<(), ArtifactError> {
    if manifest.chunks.get(index) != Some(&content_digest(bytes)) {
        return Err(ArtifactError::Integrity);
    }
    let folder = staging.join(&manifest.digest);
    fs::create_dir_all(&folder)?;
    Ok(persist(
        &folder,
        &staged_chunk(staging, manifest, index),
        bytes,
    )?)
}

pub fn install_artifact(
    staging: &Path,
    root: &Path,
    manifest: &Manifest,
) -> Result<Installed, ArtifactError> {
    let mut parts = Path::new(&manifest.name).components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return Err(ArtifactError::Escaped);
    }
    let target = root.join(&manifest.name);
    let installed = fs::symlink_metadata(&target).is_ok_and(|found| found.is_file())
        && content_digest(&fs::read(&target)?) == manifest.digest;
    let outcome = if installed {
        Installed::Already
    } else {
        let mut content = Vec::new();
        for index in 0..manifest.chunks.len() {
            content.extend(fs::read(staged_chunk(staging, manifest, index))?);
        }
        if content_digest(&content) != manifest.digest {
            return Err(ArtifactError::Integrity);
        }
        persist(root, &target, &content)?;
        Installed::Written
    };
    match fs::remove_dir_all(staging.join(&manifest.digest)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(outcome),
    }
}

pub fn release_artifact(
    home: &Coordinator,
    viewer: &PeerIdentity,
    task: &TaskId,
) -> Result<Vec<u8>, ArtifactError> {
    if viewer != home.identity() {
        home.confirms(viewer)?;
    }
    let shared: Shared = journal::get(home, &key(task))?.ok_or(ArtifactError::Missing)?;
    let content = read_confined(&shared.root, &shared.name)?;
    if content_digest(&content) == shared.digest {
        Ok(content)
    } else {
        Err(ArtifactError::Integrity)
    }
}
