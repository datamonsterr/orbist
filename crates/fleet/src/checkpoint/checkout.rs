//! Cross-process turn and restore admission. Keep leases outside the checkout:
//! recovery can replace the entire directory, including its Git metadata.
use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::CheckpointError;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "Checkout in use by {runs:?}. Wait for completion or rewind the conversation without restoring files."
)]
pub struct CheckoutBusy {
    pub runs: Vec<String>,
    pub alternative: Alternative,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Alternative {
    RewindConversationOnly,
}

#[derive(Serialize, Deserialize)]
struct Lease {
    path: PathBuf,
    checkout: PathBuf,
    run: Option<String>,
    subtree: bool,
}

fn canonical(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    for parent in absolute.ancestors() {
        match parent.canonicalize() {
            Ok(root) => {
                let suffix = absolute.strip_prefix(parent).map_err(io::Error::other)?;
                if suffix
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
                {
                    return Err(io::Error::from(io::ErrorKind::InvalidInput));
                }
                return Ok(root.join(suffix));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from(io::ErrorKind::NotFound))
}

fn checkout(path: &Path) -> io::Result<PathBuf> {
    // A linked worktree has a .git file and its own checkout, even when nested.
    for parent in path.ancestors() {
        if parent.join(".git").try_exists()? {
            return Ok(parent.to_owned());
        }
    }
    Ok(path.to_owned())
}

fn conflicts(target: &Lease, active: &Lease) -> bool {
    (target.run.is_none() || active.run.is_none())
        && (target.checkout == active.checkout
            || (target.subtree && active.path.starts_with(&target.path))
            || (active.subtree && target.path.starts_with(&active.path)))
}

fn registry() -> io::Result<PathBuf> {
    let root = std::env::home_dir()
        .ok_or_else(|| io::Error::other("No home for checkout reservations"))?
        .join(".orbist/checkout-leases");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&root)?;
    Ok(root)
}

fn open(path: &Path) -> io::Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

/// A live shared lock witnesses ownership. Process exit releases it even if the
/// lease was only partly written. The next admission reclaims unlocked records.
#[must_use]
pub struct Reservation {
    _owner: File,
}

impl Reservation {
    pub fn turn(directory: &Path, run: &str) -> io::Result<Self> {
        match acquire(directory, Some(run), false)? {
            Ok(lease) => Ok(lease),
            Err(busy) => Err(io::Error::new(io::ErrorKind::WouldBlock, busy)),
        }
    }

    pub fn restore(directory: &Path) -> Result<Self, CheckpointError> {
        acquire(directory, None, false)?.map_err(Into::into)
    }

    pub(crate) fn tree(directory: &Path) -> Result<Self, CheckpointError> {
        acquire(directory, None, true)?.map_err(Into::into)
    }
}

fn acquire(
    directory: &Path,
    run: Option<&str>,
    subtree: bool,
) -> io::Result<Result<Reservation, CheckoutBusy>> {
    let root = registry()?;
    loop {
        // Re-resolve after waiting: the restore can create a new worktree.
        let gate = open(&root.join("admission"))?;
        gate.lock()?;
        let path = canonical(directory)?;
        let request = Lease {
            checkout: if subtree {
                path.clone()
            } else {
                checkout(&path)?
            },
            path,
            run: run.map(str::to_owned),
            subtree,
        };
        let mut busy = Vec::new();
        let mut waiting = None;
        for item in fs::read_dir(&root)? {
            let path = item?.path();
            if path.extension().is_none_or(|ext| ext != "lease") {
                continue;
            }
            let owner = open(&path)?;
            match owner.try_lock() {
                Ok(()) => {
                    drop(owner);
                    fs::remove_file(path)?;
                    continue;
                }
                Err(TryLockError::Error(e)) => return Err(e),
                Err(TryLockError::WouldBlock) => {}
            }
            let active: Lease = serde_json::from_reader(&owner)?;
            if conflicts(&request, &active) {
                if request.run.is_some() {
                    waiting = Some(owner);
                    break;
                }
                busy.push(active.run.unwrap_or_else(|| "another restore".into()));
            }
        }
        if let Some(owner) = waiting {
            drop(gate);
            owner.lock()?;
            continue;
        }
        if !busy.is_empty() {
            busy.sort();
            return Ok(Err(CheckoutBusy {
                runs: busy,
                alternative: Alternative::RewindConversationOnly,
            }));
        }
        let id = orbist_remote::handoff::generate_handoff_id().map_err(io::Error::other)?;
        let owner = File::create_new(root.join(format!("{id}.lease")))?;
        serde_json::to_writer(&owner, &request)?;
        owner.sync_all()?;
        owner.lock_shared()?;
        return Ok(Ok(Reservation { _owner: owner }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_conflicts_only_with_overlapping_writers() {
        let turn = Lease {
            path: "work/repo".into(),
            checkout: "work/repo".into(),
            run: Some("task".into()),
            subtree: false,
        };
        let mut restore = Lease {
            path: "work/repo".into(),
            checkout: "work/repo".into(),
            run: None,
            subtree: false,
        };
        assert!(conflicts(&restore, &turn));
        assert!(conflicts(&turn, &restore));
        assert!(!conflicts(&turn, &turn));
        restore.path = "work".into();
        restore.checkout = "work".into();
        assert!(!conflicts(&restore, &turn));
        restore.subtree = true;
        assert!(conflicts(&restore, &turn));
        assert!(conflicts(&turn, &restore));
    }
}
