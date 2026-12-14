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
    if !DELIVERY_ACTIONS.contains(&effect)
        || work::grants(home, task)?.is_empty()
        || work::allows(home, task, effect)?
    {
        return Ok(());
    }
    let held = journal::put(format!("{PREFIX}{effect}"), &effect)?;
    journal.record(&[held])?;
    Err(GrantError::Missing)
}

pub fn grant_holds(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    journal::scan(journal, PREFIX)
}
