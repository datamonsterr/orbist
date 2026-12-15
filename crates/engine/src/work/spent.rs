use orbist_domain::{
    projects::NavigationTarget,
    tasks::{AttemptId, AttemptRef, TaskId},
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{NodeKey, PeerIdentity, Refusal, TaskOrder};

use super::{SteerError, authorize, intake};
use crate::journal;

const DECIDED: &str = "spent-decision/";
const SPENT: &str = "spent";

#[derive(Debug, thiserror::Error)]
pub enum SpentError {
    #[error("the task is not held on a spent allowance")]
    NotHeld,
    #[error(transparent)]
    Sender(#[from] SteerError),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

pub fn hold_spent(home: &mut Coordinator, task: &TaskId) -> Result<(), SpentError> {
    let held = journal::put(journal::held_key(&task.0), &(&task.0, SPENT))?;
    Ok(home.commit_with(None, &[held])?)
}

pub fn answer_spent(
    home: &mut Coordinator,
    peer: &PeerIdentity,
    task: &TaskId,
    answer: &str,
    worker: &NodeKey,
) -> Result<Option<TaskOrder>, SpentError> {
    authorize(home, peer)?;
    let order_key = format!("order/{}", task.0);
    let decided = format!("{DECIDED}{}", task.0);
    if journal::get::<String>(home, &decided)?.is_some() {
        return Ok(journal::get(home, &order_key)?);
    }
    let held: Option<(String, String)> = journal::get(home, &journal::held_key(&task.0))?;
    if held.is_none_or(|(_, reason)| reason != SPENT) {
        return Err(SpentError::NotHeld);
    }
    if answer != "continue" {
        return Ok(None);
    }
    let attempt = AttemptRef {
        task_id: task.clone(),
        attempt_id: AttemptId("1".to_owned()),
    };
    let order = TaskOrder {
        attempt: attempt.clone(),
        target: NavigationTarget::Global,
        instructions: Vec::new(),
        grants: Vec::new(),
    };
    let mut changes = intake::queued_task(home, task, order.target, "")?;
    changes.push(journal::put(order_key, &order)?);
    changes.push(journal::put(decided, &format!("{}:{answer}", task.0))?);
    changes.push(journal::delete(journal::held_key(&task.0)));
    home.commit_with(Some((worker, attempt)), &changes)?;
    Ok(Some(order))
}

pub fn spent_decisions(home: &Coordinator) -> Result<Vec<String>, ReplicaError> {
    journal::list(home, DECIDED)
}
