use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{PeerIdentity, Refusal, STEERING, Steering};

use crate::journal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SteerError {
    #[error("revoked")]
    Revoked,
    #[error("unsupported")]
    Unsupported,
    #[error("wrong pin")]
    WrongPin,
    #[error("foreign tailnet")]
    ForeignTailnet,
    #[error("stale")]
    Stale,
    #[error(transparent)]
    Unavailable(#[from] Refusal),
}

fn mail_prefix(task: &TaskId) -> String {
    format!("mail/{}/", task.0)
}

fn mail_key(task: &TaskId, sequence: u64) -> String {
    format!("{}{sequence:020}", mail_prefix(task))
}

fn sequence_key(task: &TaskId) -> String {
    format!("mail-sequence/{}", task.0)
}

fn generation_key(task: &TaskId) -> String {
    format!("generation/{}", task.0)
}

fn inbox_prefix(task: &TaskId) -> String {
    format!("inbox/{}/", task.0)
}

fn cursor_key(task: &TaskId) -> String {
    format!("inbox-cursor/{}", task.0)
}

fn unavailable<E>(_error: E) -> SteerError {
    SteerError::Unavailable(Refusal::StorageUnavailable)
}

pub fn authorize(home: &Coordinator, peer: &PeerIdentity) -> Result<(), SteerError> {
    if peer == home.identity() {
        return Ok(());
    }
    home.confirms(peer).map_err(|refusal| match refusal {
        Refusal::ForeignTailnet => SteerError::ForeignTailnet,
        Refusal::Revoked => SteerError::Revoked,
        _ => SteerError::WrongPin,
    })?;
    if home.capabilities(&peer.node_key).contains(STEERING) {
        Ok(())
    } else {
        Err(SteerError::Unsupported)
    }
}

pub fn generation(home: &Coordinator, task: &TaskId) -> Result<u64, ReplicaError> {
    Ok(journal::get(home, &generation_key(task))?.unwrap_or_default())
}

pub fn steer(
    home: &mut Coordinator,
    sender: &PeerIdentity,
    task: &TaskId,
    composed_at: u64,
    text: &str,
) -> Result<(), SteerError> {
    authorize(home, sender)?;
    let current = generation(home, task).map_err(unavailable)?;
    if composed_at != current {
        orbist_trace::event!(
            "steering.rejected",
            "task": task.0,
            "reason": "stale",
            "composed_at": composed_at,
            "current": current,
        );
        return Err(SteerError::Stale);
    }
    let sequence = journal::get::<u64>(home, &sequence_key(task))
        .map_err(unavailable)?
        .unwrap_or_default()
        + 1;
    let mail = Steering {
        task: task.clone(),
        sequence,
        generation: current,
        text: text.to_owned(),
    };
    let changes = [
        journal::put(sequence_key(task), &sequence).map_err(unavailable)?,
        journal::put(mail_key(task, sequence), &mail).map_err(unavailable)?,
    ];
    home.commit_with(None, &changes)?;
    orbist_trace::event!(
        "steering.sent",
        "task": task.0,
        "sequence": sequence,
        "generation": current,
        "text": text,
    );
    Ok(())
}

pub fn switch_model(home: &mut Coordinator, task: &TaskId) -> Result<(), SteerError> {
    let next = generation(home, task).map_err(unavailable)? + 1;
    let mut changes = vec![journal::put(generation_key(task), &next).map_err(unavailable)?];
    for mail in pending(home, task).map_err(unavailable)? {
        changes.push(journal::delete(mail_key(task, mail.sequence)));
    }
    home.commit_with(None, &changes)?;
    orbist_trace::event!(
        "steering.generation_advanced",
        "task": task.0,
        "generation": next,
    );
    Ok(())
}

pub fn pending(home: &Coordinator, task: &TaskId) -> Result<Vec<Steering>, ReplicaError> {
    journal::list(home, &mail_prefix(task))
}

pub fn acknowledge(home: &mut Coordinator, task: &TaskId, through: u64) -> Result<(), SteerError> {
    let delivered: Vec<_> = pending(home, task)
        .map_err(unavailable)?
        .into_iter()
        .filter(|mail| mail.sequence <= through)
        .map(|mail| journal::delete(mail_key(task, mail.sequence)))
        .collect();
    Ok(home.commit_with(None, &delivered)?)
}

pub fn receive(journal: &mut impl Durable, mail: &Steering) -> Result<u64, ReplicaError> {
    let cursor: u64 = journal::read(journal, &cursor_key(&mail.task))?.unwrap_or_default();
    let resumes_after_switch = journal::read::<u64>(journal, &generation_key(&mail.task))?
        .unwrap_or_default()
        < mail.generation;
    if mail.sequence <= cursor || (mail.sequence > cursor + 1 && !resumes_after_switch) {
        return Ok(cursor);
    }
    journal.record(&[
        journal::put(
            format!("{}{:020}", inbox_prefix(&mail.task), mail.sequence),
            &mail.text,
        )?,
        journal::put(cursor_key(&mail.task), &mail.sequence)?,
        journal::put(generation_key(&mail.task), &mail.generation)?,
    ])?;
    orbist_trace::event!(
        "steering.received",
        "task": mail.task.0,
        "sequence": mail.sequence,
        "generation": mail.generation,
    );
    Ok(mail.sequence)
}

pub fn inbox(journal: &impl Durable, task: &TaskId) -> Result<Vec<String>, ReplicaError> {
    journal::scan(journal, &inbox_prefix(task))
}
