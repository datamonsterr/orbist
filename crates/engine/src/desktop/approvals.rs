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
    #[serde(default)]
    pub risk: String,
    #[serde(default)]
    pub command: String,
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

fn check(home: &mut Coordinator, id: &str, operation: &Operation) -> Result<(), Refused> {
    let outcome = perform(home, id, operation);
    orbist_trace::event!("approval.requested", "task": operation.task, "action": operation.action,
    "approval_id": id, "outcome": match &outcome {
        Ok(()) => "allowed",
        Err(Refused::Order(_)) => "waiting",
        Err(_) => "denied",
    });
    outcome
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
    let harness = execution::harness_for(&run.provider);
    let summarized = ask.summarize(Some(harness));
    let summary = host::scrubbed(&summarized.summary);
    let risk = summarized.risk.label().to_owned();
    let command = host::scrubbed(&summarized.command);
    let earlier = journal::list::<Kept>(home, APPROVALS)?
        .into_iter()
        .find(|kept| kept.approval.task == task && kept.approval.summary == summary);
    if let Some(Kept { approval, allowed }) = earlier {
        orbist_trace::event!("approval.reused", "task": task, "approval_id": approval.id,
            "allowed": allowed);
        return match allowed {
            None => Ok(Ruled::Waiting(Box::new(approval))),
            Some(allowed) => {
                forget(home, &approval.id)?;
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
    match check(home, &id, &operation) {
        Ok(()) => Ok(Ruled::Allowed),
        Err(Refused::Order(_)) => {
            let approval = Approval {
                id,
                task: task.to_owned(),
                summary,
                risk,
                command,
                operation,
            };
            keep(home, &approval, None)?;
            Ok(Ruled::Waiting(Box::new(approval)))
        }
        Err(_) => Ok(Ruled::Denied),
    }
}

pub fn decide_waiting(
    home: &mut Coordinator,
    approval: &Approval,
    allow: bool,
) -> Result<bool, ReplicaError> {
    orbist_trace::event!("approval.decided", "task": approval.task, "allowed": allow);
    let allowed = decide_approval(home, approval, allow)?;
    keep(home, approval, Some(allowed))?;
    host::resume_answered(home, &approval.task)?;
    Ok(allowed)
}

pub fn decide_approval(
    home: &mut Coordinator,
    approval: &Approval,
    allow: bool,
) -> Result<bool, ReplicaError> {
    apply_approval(home, approval, allow).inspect(|allowed| {
        orbist_trace::event!("approval.decided", "task": approval.task, "approval_id": approval.id,
            "requested_allow": allow, "allowed": allowed);
    })
}

pub fn decide_approval_always(
    home: &mut Coordinator,
    approval: &Approval,
) -> Result<bool, ReplicaError> {
    let lifetime = if matches!(approval.risk.as_str(), "secrets" | "network") {
        Lifetime::Once
    } else {
        Lifetime::Always
    };
    apply_approval_with_lifetime(home, approval, true, lifetime).inspect(|allowed| {
        orbist_trace::event!(
            "approval.decided_always",
            "task": approval.task,
            "approval_id": approval.id,
            "allowed": allowed,
        );
    })
}

fn apply_approval(
    home: &mut Coordinator,
    approval: &Approval,
    allow: bool,
) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("decide_approval records the result after policy checks");
    apply_approval_with_lifetime(home, approval, allow, Lifetime::Once)
}

fn apply_approval_with_lifetime(
    home: &mut Coordinator,
    approval: &Approval,
    allow: bool,
    lifetime: Lifetime,
) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Callers record the approval decision after policy checks");
    forget(home, &approval.id)?;
    if !allow {
        execution::withhold(&mut Journal(home), &approval.id, Consent::Denied)?;
        return Ok(false);
    }
    let review = Review::of(approval.operation.clone());
    let Ok(grant) = review.approve(&approval.operation, lifetime) else {
        return Ok(false);
    };
    execution::approve(&mut Journal(home), &approval.id, &grant)?;
    Ok(perform(home, &approval.id, &approval.operation).is_ok())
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
        orbist_trace::event!("approval.reused", "task": operation.task,
            "approval_id": kept.approval.id, "allowed": kept.allowed);
        let Some(allowed) = kept.allowed else {
            return Ok(false);
        };
        forget(home, &kept.approval.id)?;
        return Ok(allowed);
    }
    let number: u64 = journal::get(home, ASKED)?.unwrap_or_default();
    super::records::commit(home, &[journal::put(ASKED.into(), &(number + 1))?])?;
    let id = format!("mcp-proxy/approval/{number}");
    match check(home, &id, &operation) {
        Ok(()) => Ok(true),
        Err(Refused::Order(_)) => {
            let approval = Approval {
                id,
                task: operation.task.clone(),
                summary: format!(
                    "Launch MCP server {} in {} ({digest})",
                    host::scrubbed(server),
                    host::scrubbed(directory)
                ),
                risk: "writes".to_owned(),
                command: host::scrubbed(server),
                operation,
            };
            keep(home, &approval, None)?;
            Ok(false)
        }
        Err(_) => Ok(false),
    }
}
