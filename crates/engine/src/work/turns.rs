use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub nonce: String,
    pub account: String,
    pub session: String,
    pub workspace: String,
    pub generation: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TurnState {
    #[serde(default)]
    criteria: Vec<String>,
    binding: Binding,
    history: Vec<String>,
    expired: bool,
    completed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attached {
    Warm(Vec<String>),
    Gap(Vec<String>),
}

fn gap(reason: &str) -> Attached {
    Attached::Gap(vec![reason.to_owned(), "reconstruct".to_owned()])
}

fn key(task: &TaskId) -> String {
    format!("checkpoint/{}", task.0)
}

fn state(journal: &impl Durable, task: &TaskId) -> Result<Option<TurnState>, ReplicaError> {
    journal::read(journal, &key(task))
}

fn update(
    journal: &mut impl Durable,
    task: &TaskId,
    change: impl FnOnce(&mut TurnState),
) -> Result<(), ReplicaError> {
    let Some(mut current) = state(journal, task)? else {
        return Ok(());
    };
    change(&mut current);
    journal.record(&[journal::put(key(task), &current)?])
}

pub fn checkpoint_turn(
    journal: &mut impl Durable,
    task: &TaskId,
    binding: &Binding,
    text: &str,
) -> Result<(), ReplicaError> {
    let mut history = state(journal, task)?.map_or_else(Vec::new, |current| current.history);
    history.push(text.to_owned());
    let current = TurnState {
        criteria: super::evidence::checkpoint_criteria(journal, task)?,
        binding: binding.clone(),
        history,
        expired: false,
        completed: false,
    };
    journal.record(&[journal::put(key(task), &current)?])?;
    orbist_trace::event!(
        "turn.checkpointed",
        "task": task.0,
        "session": binding.session,
        "generation": binding.generation,
    );
    Ok(())
}

pub fn expire_session(journal: &mut impl Durable, task: &TaskId) -> Result<(), ReplicaError> {
    update(journal, task, |current| current.expired = true)?;
    orbist_trace::event!("turn.session_expired", "task": task.0);
    Ok(())
}

pub fn finish_turn(journal: &mut impl Durable, task: &TaskId) -> Result<(), ReplicaError> {
    update(journal, task, |current| current.completed = true)?;
    orbist_trace::event!("turn.finished", "task": task.0);
    Ok(())
}

pub fn turn_completed(journal: &impl Durable, task: &TaskId) -> Result<bool, ReplicaError> {
    Ok(state(journal, task)?.is_some_and(|current| current.completed))
}

pub fn attach(
    journal: &impl Durable,
    task: &TaskId,
    offered: &Binding,
) -> Result<Attached, ReplicaError> {
    Ok(match state(journal, task)? {
        None => gap("no checkpoint"),
        Some(current) if current.binding != *offered => gap("identity mismatch"),
        Some(current) if current.expired => gap("session expired"),
        Some(current) => Attached::Warm(current.history),
    })
}

const MARKER: &str = "orbist-binding";

pub(crate) fn git(directory: &Path, arguments: &[&str]) -> io::Result<String> {
    orbist_trace::skip!("Git output can contain private repository content");
    Ok(String::from_utf8_lossy(&git_bytes(directory, arguments)?).into_owned())
}

pub(crate) fn git_bytes(directory: &Path, arguments: &[&str]) -> io::Result<Vec<u8>> {
    orbist_trace::skip!("Raw Git output can contain private repository content");
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    }
}

fn marker(worktree: &Path) -> io::Result<PathBuf> {
    let directory = git(worktree, &["rev-parse", "--absolute-git-dir"])?;
    Ok(Path::new(directory.trim_end()).join(MARKER))
}

pub fn bind_worktree(worktree: &Path, nonce: &str) -> io::Result<()> {
    fs::write(marker(worktree)?, nonce)
}

fn locate(repository: &Path, nonce: &str) -> io::Result<Option<PathBuf>> {
    let listed = git(repository, &["worktree", "list", "--porcelain"])?;
    Ok(listed
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .find(|worktree| {
            marker(worktree)
                .and_then(fs::read_to_string)
                .is_ok_and(|found| found == nonce)
        }))
}

#[derive(Debug, thiserror::Error)]
pub enum FollowError {
    #[error(transparent)]
    Git(#[from] io::Error),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

pub fn follow_worktree(
    journal: &mut impl Durable,
    task: &TaskId,
    repository: &Path,
) -> Result<Attached, FollowError> {
    let Some(current) = state(journal, task)? else {
        return Ok(gap("no checkpoint"));
    };
    let Some(found) = locate(repository, &current.binding.nonce)? else {
        return Ok(gap("worktree removed"));
    };
    let workspace = found.to_string_lossy().into_owned();
    update(journal, task, |current| {
        current.binding.workspace.clone_from(&workspace);
    })?;
    let binding = Binding {
        workspace,
        ..current.binding
    };
    Ok(attach(journal, task, &binding)?)
}
