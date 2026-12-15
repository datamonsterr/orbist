use orbist_fleet::{Coordinator, Durable, ReplicaError};

use crate::{journal, work};

const PREFIX: &str = "grant-hold/";
const DELIVERY_ACTIONS: [&str; 4] = ["pr", "merge", "deploy", "notify"];

#[derive(Debug, thiserror::Error)]
pub enum GrantError {
    #[error("missing grant")]
    Missing,
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

pub fn require_grant(
    journal: &mut impl Durable,
    home: &Coordinator,
    task: &str,
    effect: &str,
) -> Result<(), GrantError> {
    if work::grants(home, task)?.is_empty() {
        return Ok(());
    }
    note(journal, task, "started")?;
    if !DELIVERY_ACTIONS.contains(&effect) || work::allows(home, task, effect)? {
        return Ok(());
    }
    note(journal, task, "held")?;
    let held = journal::put(format!("{PREFIX}{effect}"), &effect)?;
    journal.record(&[held])?;
    orbist_trace::event!("grant.held", "task": task, "effect": effect);
    Err(GrantError::Missing)
}

pub fn record_done(
    journal: &mut impl Durable,
    task: &str,
    effect: &str,
) -> Result<(), ReplicaError> {
    if task_trail(journal, task)?.is_empty() {
        return Ok(());
    }
    note(journal, task, &format!("{effect}ed"))
}

pub fn task_trail(journal: &impl Durable, task: &str) -> Result<Vec<String>, ReplicaError> {
    Ok(journal::read(journal, &trail_key(task))?.unwrap_or_default())
}

fn trail_key(task: &str) -> String {
    format!("task-trail/{task}")
}

fn note(journal: &mut impl Durable, task: &str, event: &str) -> Result<(), ReplicaError> {
    let mut trail = task_trail(journal, task)?;
    if trail.iter().any(|known| known == event) {
        return Ok(());
    }
    trail.push(event.to_owned());
    journal.record(&[journal::put(trail_key(task), &trail)?])
}

pub fn grant_holds(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    journal::scan(journal, PREFIX)
}
