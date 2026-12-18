use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::Refusal;
use orbist_store::{Change, Export};

use super::{Task, Turn, blocked};
use crate::{execution::Scrubber, journal};

const HISTORY: [&str; 6] = [
    "sequence/",
    "task/",
    "turn/",
    "inbox/",
    "resumed/",
    "blocked/",
];

fn pinned_key(task: &TaskId) -> String {
    format!("pinned/{}", task.0)
}

fn closed_key(task: &TaskId) -> String {
    format!("closed/{}", task.0)
}

fn delivered_key(task: &TaskId) -> String {
    orbist_trace::skip!("Pure key for the delivery timestamp");
    format!("delivered/{}", task.0)
}

fn mark<V: serde::Serialize>(
    home: &mut Coordinator,
    key: String,
    value: &V,
) -> Result<(), Refusal> {
    let change = journal::put(key, value).map_err(|_| Refusal::StorageUnavailable)?;
    home.commit_with(None, &[change])
}

pub fn pin_task(home: &mut Coordinator, task: &TaskId) -> Result<(), Refusal> {
    mark(home, pinned_key(task), &true)
}

pub fn close_task(home: &mut Coordinator, task: &TaskId, at: u64) -> Result<(), Refusal> {
    mark(home, closed_key(task), &at)
}

pub fn mark_delivered(home: &mut Coordinator, task: &TaskId, at: u64) -> Result<(), Refusal> {
    orbist_trace::event!("work.delivered_marked", "task": task.0.clone());
    mark(home, delivered_key(task), &at)
}

pub fn finished_at(home: &Coordinator, task: &TaskId) -> Result<Option<u64>, ReplicaError> {
    orbist_trace::skip!("Read-only lookup of the recorded close or delivery time");
    let closed = journal::get::<u64>(home, &closed_key(task))?;
    let delivered = journal::get::<u64>(home, &delivered_key(task))?;
    Ok(closed.into_iter().chain(delivered).min())
}

pub fn is_pinned(home: &Coordinator, task: &TaskId) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only pin lookup");
    Ok(journal::get::<bool>(home, &pinned_key(task))?.unwrap_or_default())
}

fn expired(home: &Coordinator, task: &TaskId, cutoff: u64) -> Result<bool, ReplicaError> {
    let closed = journal::get::<u64>(home, &closed_key(task))?;
    let pinned = journal::get::<bool>(home, &pinned_key(task))?.unwrap_or_default();
    Ok(closed.is_some_and(|at| at < cutoff) && !pinned && blocked(home, &task.0)?.is_empty())
}

fn removals(home: &Coordinator, task: &TaskId) -> Result<Vec<Change>, ReplicaError> {
    orbist_trace::skip!("Pure removal list builder; the retention caller records the removal");
    let owned = [
        format!("inbox/{}/", task.0),
        format!("mail/{}/", task.0),
        format!("resumed/{}/", task.0),
    ];
    let mut keys = vec![
        closed_key(task),
        Coordinator::caller_key(&task.0),
        delivered_key(task),
        format!("order/{}", task.0),
        journal::held_key(&task.0),
    ];
    for prefix in owned {
        keys.extend(journal::keys(home, &prefix)?);
    }
    for (key, record) in journal::entries::<Task>(home, "task/")? {
        if record.id == *task {
            keys.push(key);
        }
    }
    for (key, turn) in journal::entries::<Turn>(home, "turn/")? {
        if turn.task == *task {
            keys.push(key);
        }
    }
    Ok(keys.into_iter().map(journal::delete).collect())
}

pub fn retain_tasks(home: &mut Coordinator, cutoff: u64) -> Result<Vec<TaskId>, ReplicaError> {
    let mut removed = Vec::new();
    for task in journal::list::<Task>(home, "task/")? {
        if expired(home, &task.id, cutoff)? {
            let changes = removals(home, &task.id)?;
            home.commit_with(None, &changes)
                .map_err(|_| ReplicaError::Unreplicated)?;
            removed.push(task.id);
        }
    }
    Ok(removed)
}

#[must_use]
pub fn history_export(export: Export, scrubber: &Scrubber) -> Export {
    let records = export
        .records
        .into_iter()
        .filter(|record| HISTORY.iter().any(|kind| record.key.starts_with(kind)))
        .map(|mut record| {
            record.value = scrubber.value(&record.value).value().clone();
            record
        })
        .collect();
    Export {
        schema: export.schema,
        records,
    }
}
