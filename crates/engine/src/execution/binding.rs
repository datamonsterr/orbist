use orbist_fleet::{Coordinator, Durable, OrderError, ReplicaError, approvals, spending};
use orbist_policy::Operation;
use orbist_protocol::{PeerIdentity, Refusal};
use orbist_store::Change;
use serde::{Deserialize, Serialize};

use super::{Selection, scope_of};
use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub task: String,
    pub attempt: String,
    pub machine: String,
    pub account: String,
    pub model: String,
}

impl Selection {
    pub fn bind_operation(
        &self,
        operation: &mut Operation,
        task: &str,
    ) -> Result<(), ReplicaError> {
        task.clone_into(&mut operation.task);
        operation.selection = serde_json::to_string(self)?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Offer {
    pub binds_selection: bool,
    pub peer: PeerIdentity,
}

#[derive(Debug, Clone)]
pub struct Receipt {
    pub binding: Binding,
    pub peer: PeerIdentity,
}

#[derive(Debug, Clone)]
pub enum Found {
    Launched(Receipt),
    Absent,
    Unknown,
}

pub trait Adapter {
    fn offer(&mut self, machine: &str) -> Option<Offer>;

    fn launch(&mut self, binding: &Binding) -> Option<Receipt>;

    fn find(&mut self, binding: &Binding) -> Found;
}

#[derive(Debug, thiserror::Error)]
pub enum BindError {
    #[error("no binding")]
    NoBinding,
    #[error("wrong pin")]
    WrongPin,
    #[error("foreign tailnet")]
    ForeignTailnet,
    #[error("revoked")]
    Revoked,
    #[error("adapter unavailable")]
    Unavailable,
    #[error("adapter launched a different selection")]
    Changed,
    #[error("adapter launch is uncertain and held for reconciliation")]
    Uncertain,
    #[error(transparent)]
    Approval(#[from] OrderError),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Assigned,
    Started,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Bound {
    binding: Binding,
    trail: Vec<Step>,
}

fn key(task: &str) -> String {
    format!("binding/{task}")
}

fn confirms(home: &Coordinator, peer: &PeerIdentity) -> Result<(), BindError> {
    if peer == home.identity() {
        return Ok(());
    }
    home.confirms(peer).map_err(|refusal| match refusal {
        Refusal::ForeignTailnet => BindError::ForeignTailnet,
        Refusal::Revoked => BindError::Revoked,
        _ => BindError::WrongPin,
    })
}

pub fn compatible(home: &Coordinator, offer: Option<&Offer>) -> Result<(), BindError> {
    let offer = offer.ok_or(BindError::Unavailable)?;
    confirms(home, &offer.peer)?;
    if offer.binds_selection {
        Ok(())
    } else {
        Err(BindError::NoBinding)
    }
}

pub fn intend(
    journal: &impl Durable,
    binding: &Binding,
    now: u64,
) -> Result<Vec<Change>, BindError> {
    let bound = Bound {
        binding: binding.clone(),
        trail: vec![Step::Assigned],
    };
    let mut changes = vec![journal::put(key(&binding.task), &bound)?];
    if let Some((id, approval)) = approvals(journal)?
        .into_iter()
        .find(|(id, _)| *id == binding.task)
    {
        let mut operation: Operation =
            serde_json::from_str(&approval.scope).map_err(|_| OrderError::OutOfScope)?;
        let selected = Selection {
            machine: binding.machine.clone(),
            account: binding.account.clone(),
            model: binding.model.clone(),
        };
        selected.bind_operation(&mut operation, &binding.task)?;
        operation.attempt.clone_from(&binding.attempt);
        let scope = scope_of(&operation).map_err(ReplicaError::from)?;
        changes.push(spending(journal, &id, &scope, now)?);
    }
    Ok(changes)
}

pub fn start(
    journal: &mut impl Durable,
    home: &Coordinator,
    adapter: &mut impl Adapter,
    task: &str,
) -> Result<(), BindError> {
    let bound: Bound = journal::read(journal, &key(task))?.ok_or(BindError::Unavailable)?;
    if bound.trail.contains(&Step::Started) {
        return Ok(());
    }
    let receipt = match adapter.find(&bound.binding) {
        Found::Launched(receipt) => receipt,
        Found::Absent => adapter.launch(&bound.binding).ok_or(BindError::Uncertain)?,
        Found::Unknown => return Err(BindError::Uncertain),
    };
    started(journal, home, bound, &receipt)
}

fn started(
    journal: &mut impl Durable,
    home: &Coordinator,
    mut bound: Bound,
    receipt: &Receipt,
) -> Result<(), BindError> {
    confirms(home, &receipt.peer)?;
    if receipt.binding != bound.binding {
        return Err(BindError::Changed);
    }
    bound.trail.push(Step::Started);
    let change = journal::put(key(&bound.binding.task), &bound)?;
    Ok(journal.record(&[change])?)
}

pub fn unreconciled(journal: &impl Durable, task: &str) -> Result<bool, ReplicaError> {
    let trail = binding_trail(journal, task)?;
    Ok(!trail.is_empty() && !trail.contains(&Step::Started))
}

pub fn binding_trail(journal: &impl Durable, task: &str) -> Result<Vec<Step>, ReplicaError> {
    let bound: Option<Bound> = journal::read(journal, &key(task))?;
    Ok(bound.map_or_else(Vec::new, |bound| bound.trail))
}
