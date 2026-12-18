use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, ReplicaError};

use super::{blocked, finished_at, is_pinned};
use crate::{
    desktop::{self, RunState},
    execution::forge::live::{self, Step},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    NoCopy,
    NotFinished,
    TooRecent,
    Pinned,
    Blocked,
    Running,
    Delivering,
    Dirty,
    Unmerged,
    Unchecked,
    Outside,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Swept {
    pub task: String,
    pub removed: Result<(), Kept>,
}

fn git(directory: &Path, args: &[&str]) -> Option<String> {
    orbist_trace::skip!("Repository output is private to the sweep");
    let output = Command::new("git")
        .current_dir(directory)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn inside(copies: &Path, copy: &Path) -> io::Result<PathBuf> {
    orbist_trace::skip!("Pure path confinement check");
    if copies.is_symlink() || copy.is_symlink() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let root = fs::canonicalize(copies)?;
    let found = fs::canonicalize(copy)?;
    if found.parent() == Some(root.as_path()) {
        Ok(found)
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

pub fn release_copy(copies: &Path, task: &str) -> Result<(), Kept> {
    orbist_trace::event!("work.copy_checked", "task": task.to_owned());
    let candidate = copies.join(task);
    if !candidate.join(".git").is_file() {
        return Err(Kept::NoCopy);
    }
    let copy = inside(copies, &candidate).map_err(|_| Kept::Outside)?;
    if git(&copy, &["rev-parse", "--abbrev-ref", "HEAD"])
        .as_deref()
        .map(str::trim)
        != Some("HEAD")
    {
        return Err(Kept::Unmerged);
    }
    let status = git(
        &copy,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored",
            "--ignore-submodules=none",
        ],
    )
    .ok_or(Kept::Unchecked)?;
    if !status.trim().is_empty() {
        return Err(Kept::Dirty);
    }
    let head = git(&copy, &["rev-parse", "HEAD"]).ok_or(Kept::Unchecked)?;
    let reachable = git(
        &copy,
        &[
            "for-each-ref",
            "--contains",
            head.trim(),
            "refs/heads",
            "refs/remotes",
        ],
    )
    .ok_or(Kept::Unchecked)?;
    if reachable.trim().is_empty() {
        return Err(Kept::Unmerged);
    }
    let common = git(
        &copy,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok_or(Kept::Unchecked)?;
    let target = copy.to_string_lossy().into_owned();
    let removed = Command::new("git")
        .arg("--git-dir")
        .arg(common.trim())
        .args(["worktree", "remove", &target])
        .output()
        .map_err(|_| Kept::Unchecked)?;
    if removed.status.success() {
        Ok(())
    } else {
        Err(Kept::Unchecked)
    }
}

fn hold(home: &Coordinator, task: &TaskId, cutoff: u64) -> Result<Option<Kept>, ReplicaError> {
    orbist_trace::skip!("Read-only journal checks before a copy is considered");
    let Some(at) = finished_at(home, task)? else {
        return Ok(Some(Kept::NotFinished));
    };
    if at >= cutoff {
        return Ok(Some(Kept::TooRecent));
    }
    if is_pinned(home, task)? {
        return Ok(Some(Kept::Pinned));
    }
    if !blocked(home, &task.0)?.is_empty() {
        return Ok(Some(Kept::Blocked));
    }
    if desktop::runs(home)?.iter().any(|run| {
        run.task == task.0
            && matches!(
                run.state,
                RunState::Waiting | RunState::WaitingOnUser | RunState::Working
            )
    }) {
        return Ok(Some(Kept::Running));
    }
    let delivering = live::release(home, task)?.is_some_and(|release| {
        release.pending
            || !release.hold.is_empty()
            || !matches!(release.step, Step::Complete | Step::Cancelled)
    });
    Ok(delivering.then_some(Kept::Delivering))
}

pub fn sweep_copies(
    home: &Coordinator,
    copies: &Path,
    cutoff: u64,
) -> Result<Vec<Swept>, ReplicaError> {
    orbist_trace::event!("work.copies_swept", "cutoff": cutoff);
    let Ok(entries) = fs::read_dir(copies) else {
        return Ok(Vec::new());
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    let mut swept = Vec::new();
    for name in names {
        let task = TaskId(name.clone());
        let removed = match hold(home, &task, cutoff)? {
            Some(kept) => Err(kept),
            None => release_copy(copies, &name),
        };
        orbist_trace::event!("work.copy_outcome", "task": name.clone(), "removed": removed.is_ok());
        swept.push(Swept {
            task: name,
            removed,
        });
    }
    Ok(swept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(directory: &Path, args: &[&str]) -> io::Result<()> {
        orbist_trace::skip!("Temporary Git test repository");
        let status = Command::new("git")
            .current_dir(directory)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()?;
        assert!(status.success(), "{args:?}");
        Ok(())
    }

    fn fixture() -> io::Result<(tempfile::TempDir, PathBuf, PathBuf)> {
        orbist_trace::skip!("Detached worktree test setup");
        let temp = tempfile::tempdir()?;
        let repository = temp.path().join("repo");
        let copies = temp.path().join("copies");
        fs::create_dir_all(&repository)?;
        fs::create_dir_all(&copies)?;
        run(&repository, &["init", "-q", "-b", "main"])?;
        run(
            &repository,
            &["commit", "-q", "--allow-empty", "-m", "base"],
        )?;
        let copy = copies.join("t1");
        run(
            &repository,
            &["worktree", "add", "-q", "--detach", &copy.to_string_lossy()],
        )?;
        Ok((temp, copies, copy))
    }

    #[test]
    fn a_clean_merged_copy_is_removed() -> io::Result<()> {
        orbist_trace::skip!("Temporary copy safety test");
        let (_temp, copies, copy) = fixture()?;
        assert_eq!(release_copy(&copies, "t1"), Ok(()));
        assert!(!copy.exists());
        Ok(())
    }

    #[test]
    fn untracked_files_keep_the_copy() -> io::Result<()> {
        orbist_trace::skip!("Temporary copy safety test");
        let (_temp, copies, copy) = fixture()?;
        fs::write(copy.join("note.txt"), "keep")?;
        assert_eq!(release_copy(&copies, "t1"), Err(Kept::Dirty));
        assert!(copy.exists());
        Ok(())
    }

    #[test]
    fn attached_task_branch_is_not_proof_of_merge() -> io::Result<()> {
        orbist_trace::skip!("Temporary copy safety test");
        let (_temp, copies, copy) = fixture()?;
        run(&copy, &["checkout", "-qb", "task"])?;
        run(&copy, &["commit", "-q", "--allow-empty", "-m", "work"])?;
        assert_eq!(release_copy(&copies, "t1"), Err(Kept::Unmerged));
        assert!(copy.exists());
        Ok(())
    }

    #[test]
    fn unmerged_commits_keep_the_copy() -> io::Result<()> {
        orbist_trace::skip!("Temporary copy safety test");
        let (_temp, copies, copy) = fixture()?;
        run(&copy, &["commit", "-q", "--allow-empty", "-m", "work"])?;
        assert_eq!(release_copy(&copies, "t1"), Err(Kept::Unmerged));
        assert!(copy.exists());
        Ok(())
    }

    #[test]
    fn a_missing_or_escaping_copy_is_never_touched() -> io::Result<()> {
        orbist_trace::skip!("Temporary copy safety test");
        let (temp, copies, _copy) = fixture()?;
        assert_eq!(release_copy(&copies, "none"), Err(Kept::NoCopy));
        let outside = temp.path().join("repo");
        fs::write(outside.join(".git-marker"), "x")?;
        assert_eq!(release_copy(&copies, "../repo"), Err(Kept::NoCopy));
        assert!(outside.exists());
        Ok(())
    }
}
