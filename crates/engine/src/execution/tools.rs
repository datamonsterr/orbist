use std::collections::BTreeMap;

use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_policy::{Operation, Permission};
use orbist_protocol::PeerIdentity;

use super::{
    effects::{Admission, ExternalService, invoke},
    gate::{self, Refused, Request},
};
use crate::{journal, work};

pub const TOOL_ADAPTERS: [&str; 6] = [
    "shell",
    "local MCP",
    "browser sign-in",
    "secret",
    "builtin integration",
    "external integration",
];

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("revoked")]
    Revoked,
    #[error("missing grant")]
    Ungranted,
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

pub struct ToolCall<'a> {
    pub task: &'a str,
    pub tool: &'a str,
    pub peer: &'a PeerIdentity,
    pub now: u64,
}

fn revoked_key(task: &str) -> String {
    format!("tools-revoked/{task}")
}

pub fn revoke_tools(
    journal: &mut impl Durable,
    home: &mut Coordinator,
    task: &str,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(revoked_key(task), &true)?])?;
    work::revoke_grants(home, task)?;
    orbist_trace::event!("tool.revoked", "task": task);
    Ok(())
}

pub fn use_tool(
    journal: &mut impl Durable,
    home: &Coordinator,
    service: &mut impl ExternalService,
    call: &ToolCall<'_>,
) -> Result<String, ToolError> {
    if call.tool.trim().is_empty() || call.tool == "code.run" {
        return Err(ToolError::Ungranted);
    }
    if journal::read::<bool>(journal, &revoked_key(call.task))?.unwrap_or_default() {
        orbist_trace::event!("tool.call", "task": call.task, "tool": call.tool, "outcome": "revoked");
        return Err(ToolError::Revoked);
    }
    if !work::allows(home, call.task, call.tool)? {
        orbist_trace::event!("tool.call", "task": call.task, "tool": call.tool, "outcome": "ungranted");
        return Err(ToolError::Ungranted);
    }
    gate::permit(journal, call.tool, Permission::Allow).map_err(|_| ReplicaError::Unreplicated)?;
    let operation = Operation {
        actor: call.peer.device_name.clone(),
        project: "global".to_owned(),
        task: call.task.to_owned(),
        attempt: "1".to_owned(),
        step: call.tool.to_owned(),
        pin: call.peer.node_key.0.clone(),
        selection: "local".to_owned(),
        action: call.tool.to_owned(),
        command_revision: 1,
        inputs: BTreeMap::new(),
        data_version: "1".to_owned(),
        scope: call.tool.to_owned(),
        destination: call.tool.to_owned(),
        policy_revision: gate::policy_revision(journal, call.tool)?,
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let request = Request {
        effect: call.tool,
        operation: &operation,
        peer: call.peer,
        now: call.now,
    };
    match gate::commit(journal, home, &request)? {
        Admission::Recorded(result) => {
            orbist_trace::event!("tool.call", "task": call.task, "tool": call.tool, "outcome": "recorded");
            Ok(result)
        }
        Admission::Invoke(committed) => {
            let outcome = invoke(journal, service, committed).map_err(Refused::from);
            orbist_trace::event!(
                "tool.call",
                "task": call.task,
                "tool": call.tool,
                "outcome": if outcome.is_ok() { "invoked" } else { "error" },
            );
            Ok(outcome?)
        }
    }
}
