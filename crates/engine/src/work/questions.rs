use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::Refusal;

use super::{NoticeState, PublishError, notifications::notice_key, publish};
use crate::journal;

fn blocked_prefix(task: &str) -> String {
    format!("blocked/{task}/")
}

pub fn block(home: &mut Coordinator, task: &str, question: &str) -> Result<(), PublishError> {
    let key = format!("{}{question}", blocked_prefix(task));
    let change = journal::put(key, &question).map_err(|_| Refusal::StorageUnavailable)?;
    home.commit_with(None, &[change])?;
    let origin = home.identity().clone();
    publish(home, &origin, question)?;
    orbist_trace::event!("task.blocked", "task": task);
    Ok(())
}

pub fn blocked(home: &Coordinator, task: &str) -> Result<Vec<String>, ReplicaError> {
    journal::list(home, &blocked_prefix(task))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReplyError {
    #[error("stale")]
    Stale,
    #[error("wrong task")]
    WrongTask,
    #[error("answered")]
    Answered,
    #[error(transparent)]
    Refused(#[from] Refusal),
}

fn resumed_prefix(task: &str) -> String {
    format!("resumed/{task}/")
}

pub fn resumed(home: &Coordinator, task: &str) -> Result<Vec<String>, ReplicaError> {
    journal::list(home, &resumed_prefix(task))
}

pub fn reply(home: &mut Coordinator, task: &str, question: &str) -> Result<(), ReplyError> {
    let unavailable = |_| Refusal::StorageUnavailable;
    let asked = question.to_owned();
    if resumed(home, task).map_err(unavailable)?.contains(&asked) {
        return Err(ReplyError::Answered);
    }
    let waiting = blocked(home, task).map_err(unavailable)?;
    if !waiting.contains(&asked) {
        return Err(if waiting.is_empty() {
            ReplyError::WrongTask
        } else {
            ReplyError::Stale
        });
    }
    let resume =
        journal::put(format!("{}{question}", resumed_prefix(task)), &asked).map_err(unavailable)?;
    let unblock = journal::delete(format!("{}{question}", blocked_prefix(task)));
    let settle = journal::put(notice_key(question), &NoticeState::Answered).map_err(unavailable)?;
    home.commit_with(None, &[unblock, resume, settle])?;
    orbist_trace::event!("task.unblocked", "task": task);
    Ok(())
}
