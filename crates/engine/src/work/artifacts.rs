use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{PeerIdentity, Refusal};
use serde::{Deserialize, Serialize};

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
