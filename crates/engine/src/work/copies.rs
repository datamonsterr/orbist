use std::{
    io,
    path::{Component, Path, PathBuf},
};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, ReplicaError};

use super::turns::git;
use crate::journal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unprepared {
    #[error("full disk")]
    DiskFull,
    #[error("incompatible worker")]
    Incompatible,
    #[error("offline")]
    Offline,
    #[error("copy failed")]
    Failed,
}

impl From<io::Error> for Unprepared {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::StorageFull || error.to_string().contains("No space left")
        {
            Self::DiskFull
        } else {
            Self::Failed
        }
    }
}

pub fn isolate_copy(
    repository: &Path,
    copies: &Path,
    task: &TaskId,
) -> Result<PathBuf, Unprepared> {
    let mut parts = Path::new(&task.0).components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return Err(Unprepared::Failed);
    }
    let copy = copies.join(&task.0);
    if copy.join(".git").is_file() {
        return Ok(copy);
    }
    let target = copy.to_string_lossy();
    git(repository, &["worktree", "add", "-q", "--detach", &target])?;
    Ok(copy)
}

pub fn prepare_copy(
    home: &mut Coordinator,
    task: &TaskId,
    prepared: Result<PathBuf, Unprepared>,
) -> Result<Option<PathBuf>, ReplicaError> {
    let key = journal::held_key(&task.0);
    let (change, copy) = match prepared {
        Ok(copy) => (journal::delete(key), Some(copy)),
        Err(reason) => (journal::put(key, &(&task.0, reason.to_string()))?, None),
    };
    home.commit_with(None, &[change])
        .map_err(|_| ReplicaError::Unreplicated)?;
    Ok(copy)
}
