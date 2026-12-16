use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use orbist_domain::tasks::AttemptRef;
use sha2::{Digest, Sha256};

use super::config::ensure_private_dir;

const WORKTREES_DIR: &str = "worktrees";

fn git_command(directory: &Path) -> Command {
    orbist_trace::skip!("Builds a git command value with no execution");
    let mut command = Command::new("git");
    command
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}

fn run_git(directory: &Path, arguments: &[&str]) -> io::Result<String> {
    orbist_trace::skip!("Runs git and returns its output, which can hold file contents");
    let output = git_command(directory).args(arguments).output()?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(io::Error::other(if stderr.is_empty() {
            "git command failed".to_owned()
        } else {
            stderr
        }))
    }
}

fn worktree_name(attempt: &AttemptRef) -> String {
    orbist_trace::skip!("worktree_name is a pure read over its arguments and records nothing");
    let mut hasher = Sha256::new();
    hasher.update(attempt.task_id.0.as_bytes());
    hasher.update([0]);
    hasher.update(attempt.attempt_id.0.as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    base16ct::lower::encode_string(&digest[..16])
}

pub(super) fn worktrees_root(directory: &Path) -> PathBuf {
    orbist_trace::skip!("worktrees_root is a pure read over its arguments and records nothing");
    directory.join(WORKTREES_DIR)
}

pub(super) fn prepare_worktree(
    directory: &Path,
    repository: &Path,
    attempt: &AttemptRef,
) -> io::Result<PathBuf> {
    orbist_trace::skip!(
        "Git worktree preparation; paths and git output stay out of the trace and failures surface through fail_before_start"
    );
    let root = worktrees_root(directory);
    ensure_private_dir(&root)?;
    let target = root.join(worktree_name(attempt));
    if target.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "worktree already exists for this attempt",
        ));
    }
    run_git(repository, &["rev-parse", "--verify", "HEAD"])?;
    let target_text = target
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "worktree path is not UTF-8"))?;
    run_git(
        repository,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "worktree",
            "add",
            "--detach",
            target_text,
            "HEAD",
        ],
    )?;
    let canonical = fs::canonicalize(&target)?;
    let canonical_root = fs::canonicalize(&root)?;
    if !canonical.starts_with(&canonical_root) || !canonical.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "created worktree escaped worker storage",
        ));
    }
    let status = run_git(&canonical, &["status", "--porcelain", "-uall"])?;
    if !status.trim().is_empty() {
        return Err(io::Error::other("created worktree is not clean"));
    }
    Ok(canonical)
}

pub(super) fn validate_handoff_id(id: &str) -> io::Result<()> {
    orbist_trace::skip!(
        "validate_handoff_id is a pure decision or conversion and the caller records the outcome"
    );
    if id.is_empty()
        || id.len() > 128
        || id.contains('/')
        || id.contains('\\')
        || id.contains("..")
        || id.chars().any(char::is_control)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid handoff identifier",
        ));
    }
    Ok(())
}

pub(super) fn confirm_existing_workspace(path: &Path) -> io::Result<PathBuf> {
    orbist_trace::skip!("Checks an existing workspace on disk and returns the verdict");
    let canonical = fs::canonicalize(path)?;
    if !canonical.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "confirmed workspace directory is missing",
        ));
    }
    Ok(canonical)
}
