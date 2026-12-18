use orbist_domain::projects::ProjectId;
use orbist_fleet::{Coordinator, ReplicaError};
use serde::{Deserialize, Serialize};

use crate::{journal, work};

const AUTHOR: &str = "desktop/identity";
const PROPOSALS: &str = "desktop/proposal/";
pub(super) const TURNS: &str = "desktop/turn/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Author {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub project: ProjectId,
    pub name: String,
    pub steps: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub tool: String,
    pub arguments: String,
    pub failed: bool,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub message: String,
    pub tokens: u64,
    #[serde(default)]
    pub duration_ms: u64,
    pub calls: Vec<Call>,
}

pub(super) fn commit(
    home: &mut Coordinator,
    changes: &[orbist_store::Change],
) -> Result<(), ReplicaError> {
    home.commit_with(None, changes)
        .map_err(|_| ReplicaError::Unreplicated)
}

pub fn save_identity(home: &mut Coordinator, author: &Author) -> Result<(), ReplicaError> {
    let change = journal::put(AUTHOR.to_owned(), author)?;
    commit(home, &[change])
}

pub fn identity_of(home: &Coordinator) -> Result<Option<Author>, ReplicaError> {
    journal::get(home, AUTHOR)
}

pub fn propose_runbook(home: &mut Coordinator, proposal: &Proposal) -> Result<(), ReplicaError> {
    let change = journal::put(format!("{PROPOSALS}{}", proposal.name), proposal)?;
    commit(home, &[change])
}

pub fn pending_proposals(home: &Coordinator) -> Result<Vec<Proposal>, ReplicaError> {
    journal::list(home, PROPOSALS)
}

pub fn dismiss_proposal(home: &mut Coordinator, name: &str) -> Result<(), ReplicaError> {
    commit(home, &[journal::delete(format!("{PROPOSALS}{name}"))])
}

pub fn approve_proposal(
    home: &mut Coordinator,
    name: &str,
    wording: Option<&str>,
) -> Result<(), work::MemoryError> {
    let Some(proposal) = journal::get::<Proposal>(home, &format!("{PROPOSALS}{name}"))? else {
        return Ok(());
    };
    let steps = wording.unwrap_or(&proposal.steps);
    work::save_runbook(home, proposal.project, &proposal.name, steps)?;
    Ok(dismiss_proposal(home, name)?)
}

pub fn record_turn(home: &mut Coordinator, task: &str, turn: &Turn) -> Result<(), ReplicaError> {
    orbist_trace::event!("turn.recorded", "task": task);
    commit(home, &[turn_change(home, task, turn)?])
}

pub(super) fn turn_change(
    home: &Coordinator,
    task: &str,
    turn: &Turn,
) -> Result<orbist_store::Change, ReplicaError> {
    orbist_trace::skip!("Pure change assembly; record_turn records the committed turn");
    let position = turns(home, task)?.len();
    journal::put(format!("{TURNS}{task}/{position:010}"), turn)
}

pub fn turns(home: &Coordinator, task: &str) -> Result<Vec<Turn>, ReplicaError> {
    journal::list(home, &format!("{TURNS}{task}/"))
}
