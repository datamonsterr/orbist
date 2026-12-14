use orbist_fleet::{Coordinator, ReplicaError};
use orbist_policy::{Lifetime, Operation, Review};
use orbist_protocol::{PeerIdentity, Refusal, Timestamp};

use super::{Journal, host};
use crate::{
    execution::{self, Ask, Authority, Consent, Refused, Request},
    journal,
};

const ASKED: &str = "desktop/asked";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub id: String,
    pub task: String,
    pub summary: String,
    operation: Operation,
}

#[derive(Debug)]
pub enum Ruled {
    Allowed,
    Denied,
    Waiting(Box<Approval>),
}

struct Local {
    identity: PeerIdentity,
    now: Timestamp,
}

impl Authority for Local {
    fn identity(&self) -> &PeerIdentity {
        &self.identity
    }

    fn confirms(&self, peer: &PeerIdentity) -> Result<(), Refusal> {
        if *peer == self.identity {
            Ok(())
        } else {
            Err(Refusal::ForeignTailnet)
        }
    }

    fn now(&self) -> Timestamp {
        self.now
    }
}

fn perform(home: &mut Coordinator, id: &str, operation: &Operation) -> Result<(), Refused> {
    let local = Local {
        identity: home.identity().clone(),
        now: home.now(),
    };
    let request = Request {
        effect: id,
        operation,
        peer: &local.identity,
        now: local.now.0,
    };
    execution::perform(&mut Journal(home), &local, &request, || {
        "allowed".to_owned()
    })
    .map(drop)
}

pub fn request_approval(
    home: &mut Coordinator,
    task: &str,
    ask: &Ask,
) -> Result<Ruled, ReplicaError> {
    let (Some(run), Some(known)) = (host::run_of(home, task)?, host::task_of(home, task)?) else {
        return Ok(Ruled::Denied);
    };
    let number: u64 = journal::get(home, ASKED)?.unwrap_or_default();
    let next = journal::put(ASKED.to_owned(), &(number + 1))?;
    super::records::commit(home, &[next])?;
    let action = format!("agent/{}", ask.tool);
    let detail = host::scrubbed(&ask.detail);
    let directory = run.directory.display().to_string();
    let operation = Operation {
        actor: run.account,
        project: known.target.conversation().0,
        task: task.to_owned(),
        attempt: run.started.to_string(),
        step: number.to_string(),
        pin: home.identity().node_key.0.clone(),
        selection: run.provider,
        policy_revision: execution::policy_revision(&Journal(home), &action)?,
        action,
        command_revision: 1,
        inputs: [("detail".to_owned(), detail.clone())].into(),
        data_version: String::new(),
        scope: directory.clone(),
        destination: directory,
        config_revision: 1,
        secrets: std::collections::BTreeMap::new(),
    };
    let id = format!("{task}/approval/{number}");
    Ok(match perform(home, &id, &operation) {
        Ok(()) => Ruled::Allowed,
        Err(Refused::Order(_)) => Ruled::Waiting(Box::new(Approval {
            id,
            task: task.to_owned(),
            summary: format!("{}: {detail}", ask.tool),
            operation,
        })),
        Err(_) => Ruled::Denied,
    })
}

pub fn decide_approval(
    home: &mut Coordinator,
    approval: &Approval,
    allow: bool,
) -> Result<bool, ReplicaError> {
    if !allow {
        execution::withhold(&mut Journal(home), &approval.id, Consent::Denied)?;
        return Ok(false);
    }
    let review = Review::of(approval.operation.clone());
    let Ok(grant) = review.approve(&approval.operation, Lifetime::Once) else {
        return Ok(false);
    };
    execution::approve(&mut Journal(home), &approval.id, &grant)?;
    Ok(perform(home, &approval.id, &approval.operation).is_ok())
}
