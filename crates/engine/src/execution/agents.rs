use std::path::Path;

use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use super::{Harness, driver_name, native_launch};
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
}

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("unsafe account name")]
    AccountName,
    #[error("no sign-in for this account")]
    NoLogin,
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

const LOGINS: &str = "login/";
const AGENTS: &str = "agent-launch/";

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

pub fn launch_agent(
    journal: &mut impl Durable,
    roots: &Path,
    agent: &str,
    account: &str,
) -> Result<AgentLaunch, AgentError> {
    let login = login(journal, account)?.ok_or(AgentError::NoLogin)?;
    let launch = AgentLaunch {
        agent: agent.to_owned(),
        account: account.to_owned(),
        command: command_for(&login.provider, &roots.join(account)),
    };
    journal.record(&[journal::put(format!("{AGENTS}{agent}"), &launch)?])?;
    Ok(launch)
}

pub fn agent_launches(journal: &impl Durable) -> Result<Vec<AgentLaunch>, ReplicaError> {
    journal::scan(journal, AGENTS)
}
