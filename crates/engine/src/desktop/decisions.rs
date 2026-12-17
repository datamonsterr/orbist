use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::Refusal;
use serde::{Deserialize, Serialize};

use crate::{journal, work};

const PREFIX: &str = "desktop/decision/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub card: String,
    pub update: String,
    pub answer: String,
}

pub fn decisions(home: &Coordinator) -> Result<Vec<Decision>, ReplicaError> {
    journal::list(home, PREFIX)
}

pub fn record_decision(
    home: &mut Coordinator,
    card: &str,
    update: &str,
    answer: &str,
) -> Result<(), ReplicaError> {
    let known = journal::entries::<Decision>(home, PREFIX)?;
    let key = known
        .iter()
        .find(|(_, decision)| decision.card == card && decision.update == update)
        .map_or_else(
            || format!("{PREFIX}{:020}", known.len()),
            |(key, _)| key.clone(),
        );
    let decision = Decision {
        card: card.to_owned(),
        update: update.to_owned(),
        answer: answer.to_owned(),
    };
    let change = journal::put(key, &decision)?;
    home.commit_with(None, &[change])
        .map_err(|_| ReplicaError::Unreplicated)
}

pub fn answer(
    home: &mut Coordinator,
    task: &str,
    question: &str,
    answer: &str,
) -> Result<(), work::ReplyError> {
    orbist_trace::event!("decision.answered", "task": task);
    let waiting = work::blocked(home, task).map_err(|_| Refusal::StorageUnavailable)?;
    if waiting.iter().any(|asked| asked == question) {
        record_decision(home, task, question, answer).map_err(|_| Refusal::StorageUnavailable)?;
    }
    let _ = work::remember_decision(home, &orbist_domain::tasks::TaskId(task.to_owned()), answer);
    work::reply(home, task, question)?;
    super::host::resume_answered(home, task).map_err(|_| Refusal::StorageUnavailable.into())
}
