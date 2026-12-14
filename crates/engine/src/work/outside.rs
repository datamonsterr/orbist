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

pub fn receive_event(
    home: &mut Coordinator,
    source: &PeerIdentity,
    event: &OutsideEvent<'_>,
) -> Result<bool, OutsideError> {
    home.confirms(source)
        .map_err(|_| OutsideError::Unverified)?;
    let ruled = journal::get::<bool>(home, &rule_key(event.target, event.kind))?;
    let seen = format!("intake-event/{}", event.id);
    if !ruled.unwrap_or_default() || journal::get::<bool>(home, &seen)?.is_some() {
        return Ok(false);
    }
    let task = TaskId(event.id.to_owned());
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
