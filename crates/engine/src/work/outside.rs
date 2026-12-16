use std::collections::BTreeSet;

use orbist_domain::{projects::NavigationTarget, tasks::TaskId};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::PeerIdentity;

use super::intake;
use crate::journal;

#[derive(Debug, thiserror::Error)]
pub enum OutsideError {
    #[error("the event source could not be verified")]
    Unverified,
    #[error("unsupported action")]
    Unsupported,
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Clone)]
pub struct OutsideEvent<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub target: NavigationTarget,
    pub text: &'a str,
}

fn rule_key(target: NavigationTarget, kind: &str) -> String {
    format!("intake-rule/{}/{kind}", target.conversation().0)
}

fn commit(home: &mut Coordinator, changes: &[orbist_store::Change]) -> Result<(), ReplicaError> {
    home.commit_with(None, changes)
        .map_err(|_| ReplicaError::Unreplicated)
}

pub fn set_intake_rule(
    home: &mut Coordinator,
    target: NavigationTarget,
    kind: &str,
) -> Result<(), ReplicaError> {
    let change = journal::put(rule_key(target, kind), &true)?;
    commit(home, &[change])
}

/// The exclusive coordinator borrow serializes intake through commit. The task and
/// its replay outcome share one journal batch, so failure or restart before commit
/// leaves no claim to release. A retry returns the original acceptance decision.
pub fn receive_event(
    home: &mut Coordinator,
    source: &PeerIdentity,
    event: &OutsideEvent<'_>,
) -> Result<bool, OutsideError> {
    home.confirms(source)
        .map_err(|_| OutsideError::Unverified)?;
    // Keep the persisted tuple flat. Tailnet and node key identify the source,
    // and NavigationTarget carries the project ID (or the global scope).
    let origin = (&source.tailnet_id, &source.node_key, event.target, event.id);
    let key = serde_json::to_string(&origin).map_err(ReplicaError::from)?;
    let seen = format!("intake-origin/{key}");
    if let Some(outcome) = journal::get::<bool>(home, &seen)? {
        return Ok(outcome);
    }
    let tasks = journal::list::<intake::Task>(home, "task/")?;
    let legacy = format!("intake-event/{}", event.id);
    if let Some(outcome) = journal::get::<bool>(home, &legacy)?
        && tasks
            .iter()
            .any(|task| task.id.0 == event.id && task.target == event.target)
    {
        return Ok(outcome);
    }
    if !journal::get::<bool>(home, &rule_key(event.target, event.kind))?.unwrap_or_default() {
        commit(home, &[journal::put(seen, &false)?])?;
        return Ok(false);
    }
    let used: BTreeSet<_> = tasks.into_iter().map(|task| task.id.0).collect();
    let mut task = TaskId(event.id.to_owned());
    let mut suffix = 1;
    while used.contains(&task.0) {
        task = TaskId(format!("{}-{suffix}", event.id));
        suffix += 1;
    }
    let mut changes = intake::queued_task(home, &task, event.target, event.text)?;
    changes.push(journal::put(seen, &true)?);
    commit(home, &changes)?;
    Ok(true)
}

pub fn admit_rule(required: &[&str], supported: &BTreeSet<&str>) -> Result<(), OutsideError> {
    if required.iter().all(|action| supported.contains(action)) {
        Ok(())
    } else {
        Err(OutsideError::Unsupported)
    }
}
