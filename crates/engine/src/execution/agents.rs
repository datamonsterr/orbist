use std::path::Path;

use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use super::{
    AgentSession, Harness, agent_session, driver_name, keep_session, native_launch, resolve_mode,
};
use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub account: String,
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLaunch {
    pub agent: String,
    pub account: String,
    pub command: Vec<String>,
    pub instructions: Option<String>,
    pub tools: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("unsafe account name")]
    AccountName,
    #[error("no sign-in for this account")]
    NoLogin,
    #[error("{tools} tools exceed the runtime limit of {limit}")]
    OverBudget { tools: usize, limit: usize },
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

const LOGINS: &str = "login/";
const AGENTS: &str = "agent-launch/";
const HELD: &str = "agent-held/";

pub const ORBIST_ACTIONS: [&str; 8] = [
    "task_create",
    "task_status",
    "task_assign",
    "crew_launch",
    "crew_steer",
    "approval_request",
    "runbook_read",
    "report_publish",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Toolset {
    pub tools: Vec<String>,
    pub limit: usize,
}

impl Default for Toolset {
    fn default() -> Self {
        Self {
            tools: ORBIST_ACTIONS.map(str::to_owned).to_vec(),
            limit: ORBIST_ACTIONS.len(),
        }
    }
}

impl Toolset {
    #[must_use]
    pub fn excess(&self) -> usize {
        self.tools.len().saturating_sub(self.limit)
    }
}

pub fn set_toolset(
    journal: &mut impl Durable,
    agent: &str,
    toolset: &Toolset,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("toolset/{agent}"), toolset)?])
}

pub fn toolset(journal: &impl Durable, agent: &str) -> Result<Toolset, ReplicaError> {
    Ok(journal::read(journal, &format!("toolset/{agent}"))?.unwrap_or_default())
}

pub fn set_instructions(
    journal: &mut impl Durable,
    agent: &str,
    instructions: &str,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(
        format!("instructions/{agent}"),
        &instructions,
    )?])
}

pub fn held_agents(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    journal::scan(journal, HELD)
}

pub fn logins(journal: &impl Durable) -> Result<Vec<Login>, ReplicaError> {
    journal::scan(journal, LOGINS)
}

#[must_use]
pub fn harness_for(provider: &str) -> Harness {
    match provider {
        "codex" => Harness::Codex,
        "claude" => Harness::Claude,
        "antigravity" => Harness::Antigravity,
        _ => Harness::Pi,
    }
}

pub fn record_login(
    journal: &mut impl Durable,
    account: &str,
    provider: &str,
) -> Result<(), AgentError> {
    let plain =
        !account.is_empty() && !account.contains(['/', '\\']) && account != "." && account != "..";
    if !plain {
        return Err(AgentError::AccountName);
    }
    let login = Login {
        account: account.to_owned(),
        provider: provider.to_owned(),
    };
    journal.record(&[journal::put(format!("{LOGINS}{account}"), &login)?])?;
    Ok(())
}

pub fn login(journal: &impl Durable, account: &str) -> Result<Option<Login>, ReplicaError> {
    journal::read(journal, &format!("{LOGINS}{account}"))
}

fn command_for(provider: &str, root: &Path) -> Vec<String> {
    let harness = harness_for(provider);
    let name = driver_name(harness).unwrap_or_default();
    let Some(launch) = native_launch(harness, root) else {
        return vec![name, provider.to_owned()];
    };
    let variables = launch
        .environment
        .iter()
        .map(|(variable, value)| format!("{variable}={value}"));
    let flags = launch
        .arguments
        .windows(2)
        .filter(|pair| pair[0] == "--gemini_dir")
        .map(|pair| pair.join("="));
    let mut command = vec![name];
    command.extend(flags);
    command.extend(variables);
    if harness != Harness::Antigravity {
        command.push(format!("{} sign-in", launch.program));
    }
    command
}

fn mode_of(account: &str) -> String {
    if account == "Auto" {
        account.to_owned()
    } else {
        format!("Pinned:{account}")
    }
}

pub fn launch_agent(
    journal: &mut impl Durable,
    roots: &Path,
    agent: &str,
    account: &str,
) -> Result<AgentLaunch, AgentError> {
    let login = resolve_mode(journal, &mode_of(account)).map_err(|_| AgentError::NoLogin)?;
    let Toolset { tools, limit } = toolset(journal, agent)?;
    let held = format!("{HELD}{agent}");
    if tools.len() > limit {
        journal.record(&[journal::put(held, &agent)?])?;
        return Err(AgentError::OverBudget {
            tools: tools.len(),
            limit,
        });
    }
    let launch = AgentLaunch {
        agent: agent.to_owned(),
        account: login.account.clone(),
        command: command_for(&login.provider, &roots.join(&login.account)),
        instructions: journal::read(journal, &format!("instructions/{agent}"))?,
        tools,
    };
    journal.record(&[
        journal::put(format!("{AGENTS}{agent}"), &launch)?,
        journal::delete(held),
    ])?;
    if agent_session(journal, agent)?.is_none() {
        let session = AgentSession {
            account: login.account,
            mode: mode_of(account),
            session: format!("session-{agent}"),
            ..AgentSession::default()
        };
        keep_session(journal, agent, &session)?;
    }
    Ok(launch)
}

pub fn finish_agent(journal: &mut impl Durable, agent: &str) -> Result<(), ReplicaError> {
    journal.record(&[journal::delete(format!("{AGENTS}{agent}"))])
}

pub fn agent_launches(journal: &impl Durable) -> Result<Vec<AgentLaunch>, ReplicaError> {
    journal::scan(journal, AGENTS)
}
