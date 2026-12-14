use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::Refusal;

use super::{PublishError, publish};
use crate::journal;

fn blocked_prefix(task: &str) -> String {
    format!("blocked/{task}/")
}

pub fn block(home: &mut Coordinator, task: &str, question: &str) -> Result<(), PublishError> {
    let key = format!("{}{question}", blocked_prefix(task));
    let change = journal::put(key, &question).map_err(|_| Refusal::StorageUnavailable)?;
    home.commit_with(None, &[change])?;
    let origin = home.identity().clone();
    publish(home, &origin, question)
}

pub fn blocked(home: &Coordinator, task: &str) -> Result<Vec<String>, ReplicaError> {
    journal::list(home, &blocked_prefix(task))
}
