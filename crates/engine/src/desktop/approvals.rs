use orbist_fleet::{Coordinator, ReplicaError};
use orbist_policy::{Lifetime, Operation, Review};
use orbist_protocol::local::{ApprovalLifetime, GrantView, PermissionView};
use orbist_protocol::{PeerIdentity, Refusal, Timestamp};
use orbist_remote::handoff::sha256_hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

use super::{Journal, host};
use crate::{
    execution::{self, Ask, Authority, Consent, Refused, Request},
    journal,
};

const MANAGED: &str = "desktop/managed-policy";
const SOURCE: &str = "managed-policy.json";
type Rules = BTreeMap<String, orbist_policy::Permission>;

pub fn load_policy(home: &mut Coordinator, data: &Path) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Configuration contains private tool names");
    let rules: Rules = match std::fs::read(data.join(SOURCE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| ReplicaError::Unconfirmed)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Rules::new(),
        Err(_) => return Err(ReplicaError::Unconfirmed),
    };
    let previous: Rules = journal::get(home, MANAGED)?.unwrap_or_default();
    if previous == rules {
        return Ok(());
    }
    for action in previous
        .keys()
        .chain(rules.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        if previous.get(action) != rules.get(action) {
            execution::revise_policy(&mut Journal(home), action)?;
        }
    }
    super::records::commit(home, &[journal::put(MANAGED.into(), &rules)?])
}

fn denied(home: &Coordinator, action: &str) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only managed ceiling for an approval");
    Ok(journal::get::<Rules>(home, MANAGED)?
        .is_some_and(|rules| rules.get(action) == Some(&orbist_policy::Permission::Deny)))
}

fn grants(home: &mut Coordinator) -> Result<Vec<(GrantView, Operation)>, ReplicaError> {
    orbist_trace::skip!("Never trace serialized approval scopes");
    let mut grants = Vec::new();
    for (key, grant) in orbist_fleet::approvals(&Journal(home))? {
        if key.strip_prefix("always:") != Some(grant.scope.as_str()) {
            continue;
        }
        let op: Operation = serde_json::from_str(&grant.scope)?;
        let detail = op.inputs.get("detail").map_or("", String::as_str);
        grants.push((
            GrantView {
                id: sha256_hex(key.as_bytes()),
                summary: host::scrubbed(&format!(
                    "{} · {} · {} · {} {detail}",
                    op.task, op.action, op.scope, op.destination
                )),
                ended: grant.revoked
                    || op.policy_revision
                        != execution::policy_revision(&Journal(home), &op.action)?,
            },
            op,
        ));
    }
    Ok(grants)
}

pub fn permissions(home: &mut Coordinator) -> Result<PermissionView, ReplicaError> {
    orbist_trace::skip!("Read-only local permission snapshot");
    let rules: Rules = journal::get(home, MANAGED)?.unwrap_or_default();
    Ok(PermissionView {
        managed: (!rules.is_empty()).then(|| (SOURCE.into(), rules.len())),
        grants: grants(home)?.into_iter().map(|(grant, _)| grant).collect(),
    })
}

pub fn revoke_grant(home: &mut Coordinator, id: &str) -> Result<(), orbist_fleet::OrderError> {
    let (_, operation) = grants(home)?
        .into_iter()
        .find(|(grant, _)| grant.id == id && !grant.ended)
        .ok_or(orbist_fleet::OrderError::Unknown)?;
    let result = execution::revoke_always(&mut Journal(home), &operation);
    orbist_trace::event!("approval.revoked","success":result.is_ok());
    result
}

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
    orbist_trace::skip!("check and decide_approval record policy outcomes");
    if denied(home, &operation.action)? {
        return Err(Refused::Denied);
    }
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
    let action = format!("agent/{}", ask.tool);
    if denied(home, &action)? || host::scrubbed(&ask.tool) != ask.tool {
        return Ok(Ruled::Denied);
    }
    let fingerprint = sha256_hex(&serde_json::to_vec(&(&ask.tool, &ask.detail))?);
    let revision = execution::policy_revision(&Journal(home), &action)?;
    let directory = run.directory.display().to_string();
    let harness = execution::harness_for(&run.provider);
    let summarized = ask.summarize(Some(harness));
    let summary = host::scrubbed(&summarized.summary);
    let risk = summarized.risk.label().to_owned();
    let command = host::scrubbed(&summarized.command);
    let earlier = journal::list::<Kept>(home, APPROVALS)?
        .into_iter()
        .find(|kept| {
            let op = &kept.approval.operation;
            op.task == task
                && op.data_version == fingerprint
                && op.scope == directory
                && op.destination == directory
                && op.actor == run.account
                && op.selection == run.provider
                && op.policy_revision == revision
                && op.pin == home.identity().node_key.0
        });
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
    let operation = Operation {
        actor: run.account,
        project: known.target.conversation().0,
        task: task.to_owned(),
        attempt: run.started.to_string(),
        step: "tool".into(),
        pin: home.identity().node_key.0.clone(),
        selection: run.provider,
        policy_revision: revision,
        action,
        command_revision: 1,
        inputs: [("detail".to_owned(), detail.clone())].into(),
        data_version: fingerprint,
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
    orbist_trace::skip!("decide records the recovered request");
    decide(home, approval, allow, ApprovalLifetime::Once, true)
}

pub fn decide_approval(
    home: &mut Coordinator,
    approval: &Approval,
    allow: bool,
) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("decide records the live request");
    decide(home, approval, allow, ApprovalLifetime::Once, false)
}

pub fn decide(
    home: &mut Coordinator,
    approval: &Approval,
    allow: bool,
    lifetime: ApprovalLifetime,
    waiting: bool,
) -> Result<bool, ReplicaError> {
    let lifetime = match lifetime {
        ApprovalLifetime::Once => Lifetime::Once,
        ApprovalLifetime::AlwaysV1 if matches!(approval.risk.as_str(), "secrets" | "network") => {
            Lifetime::Once
        }
        ApprovalLifetime::AlwaysV1 => Lifetime::Always,
    };
    let allowed = apply_approval(home, approval, allow, lifetime)?;
    orbist_trace::event!("approval.decided","task":approval.task,"approval_id":approval.id,"allowed":allowed,"always":lifetime==Lifetime::Always);
    if waiting {
        if !allowed || lifetime == Lifetime::Once {
            keep(home, approval, Some(allowed))?;
        }
        host::resume_answered(home, &approval.task)?;
    }
    Ok(allowed)
}

fn executable(path: &str) -> Option<String> {
    orbist_trace::skip!("Executable contents are private");
    let mut file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut digest = Sha256::new();
    let mut buffer = [0; 8192];
    loop {
        let n = std::io::Read::read(&mut file, &mut buffer).ok()?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    Some(sha256_hex(&digest.finalize()))
}

impl Approval {
    pub fn current(&self, home: &mut Coordinator) -> bool {
        orbist_trace::skip!("Revalidates a reviewed command without tracing its arguments");
        let op = &self.operation;
        if !matches!(denied(home, &op.action), Ok(false))
            || execution::policy_revision(&Journal(home), &op.action).ok()
                != Some(op.policy_revision)
            || op.pin != home.identity().node_key.0
        {
            return false;
        }
        if op.action != "mcp.launch" {
            return host::run_of(home, &self.task)
                .ok()
                .flatten()
                .is_some_and(|run| {
                    run.account == op.actor
                        && run.provider == op.selection
                        && run.directory.display().to_string() == op.scope
                });
        }
        if op.data_version.is_empty() {
            return false;
        }
        let scope = orbist_protocol::local::Scope::Project {
            machine: home.identity().device_name.clone(),
            project: op.project.clone(),
        };
        execution::system1::read(&Journal(home), &scope).is_ok_and(|s| {
            s.applied_revision == op.config_revision
                && s.computer_revision == op.command_revision
                && s.effective.standalone
        }) && executable(&op.destination).as_ref() == Some(&op.data_version)
    }
}

pub fn decide_approval_always(
    home: &mut Coordinator,
    approval: &Approval,
) -> Result<bool, ReplicaError> {
    decide(home, approval, true, ApprovalLifetime::AlwaysV1, false).inspect(|allowed| {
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
    lifetime: Lifetime,
) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("decide_approval records the result after policy checks");
    if allow && lifetime == Lifetime::Always && !approval.current(home) {
        return Ok(false);
    }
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
    orbist_trace::skip!("check records launch authorization without arguments");
    let action = "mcp.launch";
    if denied(home, action)? {
        return Ok(false);
    }
    let scope = orbist_protocol::local::Scope::Project {
        machine: home.identity().device_name.clone(),
        project: project.into(),
    };
    let Ok(snapshot) = execution::system1::read(&Journal(home), &scope) else {
        return Ok(false);
    };
    let version = executable(server).unwrap_or_default();
    let operation = Operation {
        actor: "local".into(),
        project: project.into(),
        task: "mcp-proxy".into(),
        attempt: String::new(),
        step: "launch".into(),
        pin: home.identity().node_key.0.clone(),
        selection: "stdio".into(),
        action: action.into(),
        command_revision: snapshot.computer_revision,
        inputs: [("argv_and_executable".into(), digest.into())].into(),
        data_version: version,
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
