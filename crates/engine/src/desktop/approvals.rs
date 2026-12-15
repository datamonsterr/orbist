use orbist_fleet::{Coordinator, ReplicaError};
use orbist_policy::{Lifetime, Operation, Review};
use orbist_protocol::{PeerIdentity, Refusal, Timestamp};
use serde::{Deserialize, Serialize};

use super::{Journal, host};
use crate::{
    execution::{self, Ask, Authority, Consent, Refused, Request},
    journal,
};

const ASKED: &str = "desktop/asked";
const APPROVALS: &str = "desktop/approval/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub task: String,
    pub summary: String,
    operation: Operation,
}

#[derive(Debug, Serialize, Deserialize)]
struct Kept {
    approval: Approval,
    allowed: Option<bool>,
}

fn key(id: &str) -> String {
    format!("{APPROVALS}{id}")
}

fn keep(
    home: &mut Coordinator,
    approval: &Approval,
    allowed: Option<bool>,
) -> Result<(), ReplicaError> {
    let kept = Kept {
        approval: approval.clone(),
        allowed,
    };
    let change = journal::put(key(&approval.id), &kept)?;
    super::records::commit(home, &[change])
}

fn forget(home: &mut Coordinator, id: &str) -> Result<(), ReplicaError> {
    super::records::commit(home, &[journal::delete(key(id))])
}

pub(super) fn forget_approvals(home: &mut Coordinator, task: &str) -> Result<(), ReplicaError> {
    let changes: Vec<_> = journal::keys(home, &key(&format!("{task}/")))?
        .into_iter()
        .map(journal::delete)
        .collect();
    super::records::commit(home, &changes)
}

pub fn pending_approvals(home: &Coordinator) -> Result<Vec<Approval>, ReplicaError> {
    Ok(journal::list::<Kept>(home, APPROVALS)?
        .into_iter()
        .filter(|kept| kept.allowed.is_none())
        .map(|kept| kept.approval)
        .collect())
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
    let detail = host::scrubbed(&ask.detail);
    let summary = format!("{}: {detail}", ask.tool);
    let earlier = journal::list::<Kept>(home, APPROVALS)?
        .into_iter()
        .find(|kept| kept.approval.task == task && kept.approval.summary == summary);
    if let Some(Kept { approval, allowed }) = earlier {
        return match allowed {
            None => Ok(Ruled::Waiting(Box::new(approval))),
            Some(allowed) => {
                forget(home, &approval.id)?;
                orbist_trace::event!(
                    "approval.resolved",
                    "task": task,
                    "tool": ask.tool,
                    "approval_id": approval.id,
                    "allowed": allowed,
                );
                Ok(if allowed {
                    Ruled::Allowed
                } else {
                    Ruled::Denied
                })
            }
        };
    }
    let number: u64 = journal::get(home, ASKED)?.unwrap_or_default();
    let next = journal::put(ASKED.to_owned(), &(number + 1))?;
    super::records::commit(home, &[next])?;
    let action = format!("agent/{}", ask.tool);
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
    match perform(home, &id, &operation) {
        Ok(()) => {
            orbist_trace::event!(
                "approval.requested",
                "task": task,
                "tool": ask.tool,
                "approval_id": id,
                "outcome": "allowed",
            );
            Ok(Ruled::Allowed)
        }
        Err(Refused::Order(_)) => {
            let approval = Approval {
                id,
                task: task.to_owned(),
                summary,
                operation,
            };
            keep(home, &approval, None)?;
            orbist_trace::event!(
                "approval.requested",
                "task": task,
                "tool": ask.tool,
                "approval_id": approval.id,
                "outcome": "waiting",
            );
            Ok(Ruled::Waiting(Box::new(approval)))
        }
        Err(_) => {
            orbist_trace::event!(
                "approval.requested",
                "task": task,
                "tool": ask.tool,
                "approval_id": id,
                "outcome": "denied",
            );
            Ok(Ruled::Denied)
        }
    }
}

pub fn decide_waiting(
    home: &mut Coordinator,
    approval: &Approval,
    allow: bool,
) -> Result<bool, ReplicaError> {
    let allowed = decide_approval(home, approval, allow)?;
    keep(home, approval, Some(allowed))?;
    Ok(allowed)
}

pub fn decide_approval(
    home: &mut Coordinator,
    approval: &Approval,
    allow: bool,
) -> Result<bool, ReplicaError> {
    forget(home, &approval.id)?;
    if !allow {
        execution::withhold(&mut Journal(home), &approval.id, Consent::Denied)?;
        orbist_trace::event!(
            "approval.decided",
            "task": approval.task,
            "approval_id": approval.id,
            "requested_allow": false,
            "allowed": false,
        );
        return Ok(false);
    }
    let review = Review::of(approval.operation.clone());
    let Ok(grant) = review.approve(&approval.operation, Lifetime::Once) else {
        orbist_trace::event!(
            "approval.decided",
            "task": approval.task,
            "approval_id": approval.id,
            "requested_allow": true,
            "allowed": false,
        );
        return Ok(false);
    };
    execution::approve(&mut Journal(home), &approval.id, &grant)?;
    let allowed = perform(home, &approval.id, &approval.operation).is_ok();
    orbist_trace::event!(
        "approval.decided",
        "task": approval.task,
        "approval_id": approval.id,
        "requested_allow": true,
        "allowed": allowed,
    );
    Ok(allowed)
}

pub fn approve_proxy(
    home: &mut Coordinator,
    project: &str,
    directory: &str,
    server: &str,
    digest: &str,
    revision: u64,
) -> Result<bool, ReplicaError> {
    let action = "mcp.launch";
    let operation = Operation {
        actor: "local".into(),
        project: project.into(),
        task: "mcp-proxy".into(),
        attempt: String::new(),
        step: "launch".into(),
        pin: home.identity().node_key.0.clone(),
        selection: "stdio".into(),
        action: action.into(),
        command_revision: 1,
        inputs: [("argv_and_executable".into(), digest.into())].into(),
        data_version: String::new(),
        scope: directory.into(),
        destination: server.into(),
        policy_revision: execution::policy_revision(&Journal(home), action)?,
        config_revision: revision,
        secrets: std::collections::BTreeMap::new(),
    };
    if let Some(kept) = journal::list::<Kept>(home, APPROVALS)?
        .into_iter()
        .find(|k| k.approval.operation == operation)
    {
        let Some(allowed) = kept.allowed else {
            return Ok(false);
        };
        forget(home, &kept.approval.id)?;
        return Ok(allowed);
    }
    let number: u64 = journal::get(home, ASKED)?.unwrap_or_default();
    super::records::commit(home, &[journal::put(ASKED.into(), &(number + 1))?])?;
    let id = format!("mcp-proxy/approval/{number}");
    match perform(home, &id, &operation) {
        Ok(()) => {
            orbist_trace::event!(
                "approval.proxy",
                "project": project,
                "server": host::scrubbed(server),
                "outcome": "allowed",
            );
            Ok(true)
        }
        Err(Refused::Order(_)) => {
            let approval = Approval {
                id,
                task: operation.task.clone(),
                summary: format!(
                    "Launch MCP server {} in {} ({digest})",
                    host::scrubbed(server),
                    host::scrubbed(directory)
                ),
                operation,
            };
            keep(home, &approval, None)?;
            orbist_trace::event!(
                "approval.proxy",
                "project": project,
                "server": host::scrubbed(server),
                "outcome": "waiting",
            );
            Ok(false)
        }
        Err(_) => {
            orbist_trace::event!(
                "approval.proxy",
                "project": project,
                "server": host::scrubbed(server),
                "outcome": "denied",
            );
            Ok(false)
        }
    }
}
