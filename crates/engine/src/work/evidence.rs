use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::Refusal;
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Trail {
    task: String,
    criteria: Vec<String>,
    #[serde(default)]
    waived: bool,
    checks: Vec<String>,
    intended: Option<String>,
    spec: Option<String>,
    finished: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    Edit,
    Verify,
    Finish,
    Nothing,
}

const PREFIX: &str = "evidence/";

fn key(task: &TaskId) -> String {
    format!("{PREFIX}{}", task.0)
}

fn trail(home: &Coordinator, task: &TaskId) -> Result<Trail, ReplicaError> {
    Ok(journal::get(home, &key(task))?.unwrap_or_else(|| Trail {
        task: task.0.clone(),
        ..Trail::default()
    }))
}

fn update(
    home: &mut Coordinator,
    task: &TaskId,
    change: impl FnOnce(&mut Trail),
) -> Result<(), Refusal> {
    let mut current = trail(home, task).map_err(|_| Refusal::StorageUnavailable)?;
    change(&mut current);
    let change = journal::put(key(task), &current).map_err(|_| Refusal::StorageUnavailable)?;
    home.commit_with(None, &[change])
}

pub(crate) fn definition(
    home: &Coordinator,
    task: &TaskId,
    criterion: &str,
    delegated: bool,
) -> Result<orbist_store::Change, ReplicaError> {
    orbist_trace::skip!("The intake or delegation commit records the definition");
    let mut current = trail(home, task)?;
    current.waived = delegated && criterion == "No automated check";
    current.criteria = vec![criterion.to_owned()];
    journal::put(key(task), &current)
}

pub(super) fn checkpoint_criteria(
    journal: &impl orbist_fleet::Durable,
    task: &TaskId,
) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::skip!("Read-only copy for turn checkpoint");
    Ok(journal::read::<Trail>(journal, &key(task))?
        .unwrap_or_default()
        .criteria)
}

pub fn require(home: &mut Coordinator, task: &TaskId, criterion: &str) -> Result<(), Refusal> {
    update(home, task, |trail| {
        trail.criteria.push(criterion.to_owned());
    })
}

pub fn criteria(home: &Coordinator, task: &TaskId) -> Result<Vec<String>, ReplicaError> {
    Ok(trail(home, task)?.criteria)
}

pub fn intend_edit(home: &mut Coordinator, task: &TaskId, digest: &str) -> Result<(), Refusal> {
    update(home, task, |trail| trail.intended = Some(digest.to_owned()))
}

pub fn record_check(home: &mut Coordinator, task: &TaskId, result: &str) -> Result<(), Refusal> {
    update(home, task, |trail| trail.checks.push(result.to_owned()))
}

pub fn finish_task(
    home: &mut Coordinator,
    task: &TaskId,
    spec: Option<&str>,
) -> Result<(), Refusal> {
    update(home, task, |trail| {
        trail.spec = spec.map(str::to_owned);
        trail.finished = true;
    })
}

pub fn finish_verified(home: &mut Coordinator, tasks: &[TaskId]) -> Result<Vec<TaskId>, Refusal> {
    let mut verified = Vec::new();
    for task in tasks {
        orbist_trace::event!("task.verification_requested","task":task.0);
        let current = trail(home, task).map_err(|_| Refusal::StorageUnavailable)?;
        if current.criteria.iter().any(|c| !c.trim().is_empty())
            && (current
                .checks
                .last()
                .is_some_and(|result| result == "passed")
                || current.waived)
        {
            finish_task(home, task, None)?;
            verified.push(task.clone());
        }
    }
    Ok(verified)
}

pub fn evidence(home: &Coordinator, task: &TaskId) -> Result<Vec<String>, ReplicaError> {
    let trail = trail(home, task)?;
    Ok(trail
        .criteria
        .into_iter()
        .chain(trail.checks)
        .chain(trail.spec)
        .collect())
}

pub fn finished_tasks(home: &Coordinator) -> Result<Vec<String>, ReplicaError> {
    Ok(journal::list::<Trail>(home, PREFIX)?
        .into_iter()
        .filter(|trail| trail.finished)
        .map(|trail| trail.task)
        .collect())
}

pub fn resume_point(
    home: &Coordinator,
    task: &TaskId,
    present: Option<&str>,
) -> Result<Resume, ReplicaError> {
    let trail = trail(home, task)?;
    Ok(if trail.finished {
        Resume::Nothing
    } else if trail.intended.as_deref() != present {
        Resume::Edit
    } else if trail.checks.is_empty() {
        Resume::Verify
    } else {
        Resume::Finish
    })
}
