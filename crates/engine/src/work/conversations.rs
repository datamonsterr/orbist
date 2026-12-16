use orbist_domain::projects::NavigationTarget;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::Refusal;
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub generation: u64,
    pub reference: String,
}

fn session_at(target: NavigationTarget, generation: u64) -> Session {
    Session {
        generation,
        reference: format!("{}#{generation}", target.conversation().0),
    }
}

fn session_key(target: NavigationTarget) -> String {
    format!("session/{}", target.conversation().0)
}

pub fn session(home: &Coordinator, target: NavigationTarget) -> Result<Session, ReplicaError> {
    Ok(journal::get(home, &session_key(target))?.unwrap_or_else(|| session_at(target, 1)))
}

pub fn replace_session(
    home: &mut Coordinator,
    target: NavigationTarget,
) -> Result<Session, Refusal> {
    let current = session(home, target).map_err(|_| Refusal::StorageUnavailable)?;
    let next = session_at(target, current.generation + 1);
    write(home, session_key(target), &next)?;
    orbist_trace::event!(
        "conversation.session_replaced",
        "conversation": target.conversation().0,
        "generation": next.generation,
    );
    Ok(next)
}

fn instructions_key(target: NavigationTarget) -> String {
    format!("instructions/{}", target.conversation().0)
}

pub fn instructions(
    home: &Coordinator,
    target: NavigationTarget,
) -> Result<Vec<String>, ReplicaError> {
    Ok(journal::get(home, &instructions_key(target))?.unwrap_or_default())
}

pub fn instruct(
    home: &mut Coordinator,
    target: NavigationTarget,
    reference: &str,
) -> Result<(), Refusal> {
    let mut all = instructions(home, target).map_err(|_| Refusal::StorageUnavailable)?;
    all.push(reference.to_owned());
    write(home, instructions_key(target), &all)
}

fn view_key(principal: &str) -> String {
    format!("view/{principal}")
}

pub fn selected(
    home: &Coordinator,
    principal: &str,
) -> Result<Option<NavigationTarget>, ReplicaError> {
    journal::get(home, &view_key(principal))
}

pub fn select(
    home: &mut Coordinator,
    principal: &str,
    target: NavigationTarget,
) -> Result<(), Refusal> {
    write(home, view_key(principal), &target)
}

fn write<V: Serialize>(home: &mut Coordinator, key: String, value: &V) -> Result<(), Refusal> {
    let change = journal::put(key, value).map_err(|_| Refusal::StorageUnavailable)?;
    home.commit_with(None, &[change])
}
