use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use super::{
    Harness, Login, agent_launches, harness_for, login, logins, routing::withdrawn, shared_state,
};
use crate::journal;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSession {
    pub account: String,
    pub mode: String,
    pub session: String,
    pub draft: String,
    pub checkpoint: Option<String>,
    pub confirmed: Option<String>,
    pub resumes: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SwitchError {
    #[error("that login is not available")]
    Unavailable,
    #[error("the checkpoint is not confirmed")]
    Unconfirmed,
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn key(agent: &str) -> String {
    format!("agent-session/{agent}")
}

pub fn agent_session(
    journal: &impl Durable,
    agent: &str,
) -> Result<Option<AgentSession>, ReplicaError> {
    journal::read(journal, &key(agent))
}

pub(crate) fn session_change(
    agent: &str,
    held: &AgentSession,
) -> Result<orbist_store::Change, ReplicaError> {
    orbist_trace::skip!("Session fields must stay out of the trace");
    journal::put(key(agent), held)
}

pub fn keep_session(
    journal: &mut impl Durable,
    agent: &str,
    held: &AgentSession,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Caller records the session transition without its contents");
    journal.record(&[session_change(agent, held)?])
}

fn usable(journal: &impl Durable, account: &str) -> Result<Option<Login>, ReplicaError> {
    if super::lease(journal, account)?.is_some_and(|held| held.holder.is_empty()) {
        return Ok(None);
    }
    Ok(match withdrawn(journal, account)? {
        Some(_) => None,
        None => login(journal, account)?,
    })
}

fn least_loaded(journal: &impl Durable) -> Result<Option<Login>, ReplicaError> {
    orbist_trace::skip!("Read-only admission ordering, launch records the choice");
    let launched = agent_launches(journal)?;
    let now = super::quota::wall_clock() / 1000;
    let mut candidates = Vec::new();
    for known in logins(journal)? {
        if known.owned && usable(journal, &known.account)?.is_some() {
            let load = launched
                .iter()
                .filter(|launch| launch.account == known.account)
                .count();
            let metrics = super::pool_account(journal, &known.account)?.metrics;
            if metrics.contains_key("cooldown")
                || metrics.get("reserve").is_some_and(|v| v == "interactive")
                || metrics
                    .get("cap")
                    .and_then(|v| v.parse::<usize>().ok())
                    .is_some_and(|cap| load >= cap)
            {
                continue;
            }
            let available = super::available(journal, &known.account, &known.provider, now)?;
            let count = journal::read::<u64>(journal, &format!("launch-count/{}", known.account))?
                .unwrap_or_default();
            candidates.push(((!available, load, count), known));
        }
    }
    candidates
        .sort_by(|first, second| (first.0, &first.1.account).cmp(&(second.0, &second.1.account)));
    Ok(candidates.into_iter().next().map(|(_, known)| known))
}

pub fn resolve_mode(journal: &impl Durable, mode: &str) -> Result<Login, SwitchError> {
    orbist_trace::skip!("Read-only login resolution from the stored mode");
    let found = if let Some(account) = mode.strip_prefix("Pinned:") {
        usable(
            journal,
            account.strip_suffix(":failover").unwrap_or(account),
        )?
    } else if mode == "Auto" {
        least_loaded(journal)?
    } else {
        usable(journal, mode)?
    };
    found.ok_or(SwitchError::Unavailable)
}

fn keeps_session(from: Harness, to: Harness) -> bool {
    from == to && !shared_state(from).is_empty()
}

pub fn switch_login(
    journal: &mut impl Durable,
    agent: &str,
    mode: &str,
) -> Result<AgentSession, SwitchError> {
    let held = agent_session(journal, agent)?.ok_or(SwitchError::Unavailable)?;
    let target = resolve_mode(journal, mode)?;
    let current = login(journal, &held.account)?.ok_or(SwitchError::Unavailable)?;
    let mut next = AgentSession {
        account: target.account.clone(),
        mode: mode.to_owned(),
        ..held.clone()
    };
    let moves = target.account != held.account;
    if moves
        && !keeps_session(
            harness_for(&current.provider),
            harness_for(&target.provider),
        )
    {
        let confirmed = held.confirmed.clone().ok_or(SwitchError::Unconfirmed)?;
        next.resumes.push(confirmed);
        next.session = format!("session-{agent}-{}", target.account);
    }
    keep_session(journal, agent, &next)?;
    orbist_trace::event!(
        "session.switched",
        "agent": agent,
        "mode": mode,
        "from_account": held.account,
        "to_account": target.account,
        "from_provider": current.provider,
        "to_provider": target.provider,
        "moved": moves,
        "session": next.session,
    );
    Ok(next)
}
