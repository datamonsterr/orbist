use std::collections::BTreeSet;

use orbist_domain::{projects::NavigationTarget, tasks::TaskId};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::PeerIdentity;

use super::intake;
use crate::journal;

#[derive(Debug, thiserror::Error)]
pub enum OutsideError {
    #[error("the event source could not be verified")]
    Unverified,
    #[error("unsupported action")]
    Unsupported,
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Clone)]
pub struct OutsideEvent<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub target: NavigationTarget,
    pub text: &'a str,
}

fn rule_key(target: NavigationTarget, kind: &str) -> String {
    format!("intake-rule/{}/{kind}", target.conversation().0)
}

fn commit(home: &mut Coordinator, changes: &[orbist_store::Change]) -> Result<(), ReplicaError> {
    home.commit_with(None, changes)
        .map_err(|_| ReplicaError::Unreplicated)
}

pub fn set_intake_rule(
    home: &mut Coordinator,
    target: NavigationTarget,
    kind: &str,
) -> Result<(), ReplicaError> {
    let change = journal::put(rule_key(target, kind), &true)?;
    commit(home, &[change])
}

pub fn receive_event(
    home: &mut Coordinator,
    source: &PeerIdentity,
    event: &OutsideEvent<'_>,
) -> Result<bool, OutsideError> {
    orbist_trace::event!("outside.event_received", "node": source.node_key.0.clone());
    home.confirms(source)
        .map_err(|_| OutsideError::Unverified)?;
    let origin = (&source.tailnet_id, &source.node_key, event.target, event.id);
    let key = serde_json::to_string(&origin).map_err(ReplicaError::from)?;
    settle(home, event, &key, None)
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct InboxEntry {
    pub source: String,
    pub target: NavigationTarget,
    pub delivery: String,
    pub kind: String,
    pub text: String,
    pub accepted: bool,
}

pub fn outside_inbox(home: &Coordinator) -> Result<Vec<InboxEntry>, ReplicaError> {
    orbist_trace::skip!("Inbox text is untrusted and stays out of traces");
    journal::list(home, "intake-inbox/")
}

/// Only for the home adapter after HMAC verification and repository mapping.
pub fn receive_webhook(
    home: &mut Coordinator,
    source: &str,
    event: &OutsideEvent<'_>,
    now: u64,
) -> Result<bool, OutsideError> {
    orbist_trace::event!("outside.webhook_received");
    let key =
        serde_json::to_string(&(source, event.target, event.id)).map_err(ReplicaError::from)?;
    settle(home, event, &key, Some((source, now)))
}

fn settle(
    home: &mut Coordinator,
    event: &OutsideEvent<'_>,
    key: &str,
    hook: Option<(&str, u64)>,
) -> Result<bool, OutsideError> {
    orbist_trace::skip!("Both authenticated adapters trace receipt before settlement");
    let seen = format!("intake-origin/{key}");
    if let Some(outcome) = journal::get::<bool>(home, &seen)? {
        return Ok(outcome);
    }
    let tasks = journal::list::<intake::Task>(home, "task/")?;
    let legacy = format!("intake-event/{}", event.id);
    if hook.is_none()
        && let Some(outcome) = journal::get::<bool>(home, &legacy)?
        && tasks
            .iter()
            .any(|task| task.id.0 == event.id && task.target == event.target)
    {
        return Ok(outcome);
    }
    let mut changes = Vec::new();
    let mut matched = None;
    let enabled = if let Some((source, _)) = hook {
        if !super::all_paused(home)? {
            for rule in crate::desktop::rules(home)? {
                if rule.when == event.kind
                    && rule.what == "Send to inbox"
                    && rule.only_if.is_empty()
                    && rule.project.is_some_and(|id| {
                        event.target
                            == NavigationTarget::Project(orbist_domain::projects::ProjectId(id))
                    })
                    && !crate::desktop::rule_paused(home, rule.id)?
                    && crate::desktop::declaration_matches(home, &rule)
                {
                    matched = Some(rule.id);
                    break;
                }
            }
        }
        let entry = InboxEntry {
            source: source.into(),
            target: event.target,
            delivery: event.id.into(),
            kind: event.kind.into(),
            text: event.text.into(),
            accepted: matched.is_some(),
        };
        changes.push(journal::put(format!("intake-inbox/{key}"), &entry)?);
        entry.accepted
    } else {
        journal::get::<bool>(home, &rule_key(event.target, event.kind))?.unwrap_or_default()
    };
    changes.push(journal::put(seen, &enabled)?);
    if !enabled {
        commit(home, &changes)?;
        return Ok(false);
    }
    let used: BTreeSet<_> = tasks.into_iter().map(|task| task.id.0).collect();
    let base = if hook.is_some() {
        format!("inbox-{}", event.id)
    } else {
        event.id.to_owned()
    };
    let mut task = TaskId(base.clone());
    let mut suffix = 1;
    while used.contains(&task.0) {
        task = TaskId(format!("{base}-{suffix}"));
        suffix += 1;
    }
    let input = if let (Some(rule), Some((_, at))) = (matched, hook) {
        let occurrence = format!("event-{key}");
        let run = crate::desktop::RuleRun {
            rule,
            at,
            task: Some(task.clone()),
            note: Some("Received for inbox triage".into()),
            occurrence,
        };
        changes.push(journal::put(
            crate::desktop::runner::run_key(rule, &run.occurrence),
            &run,
        )?);
        "Outside item awaiting inbox triage"
    } else {
        event.text
    };
    changes.extend(intake::queued_task(home, &task, event.target, input)?);
    commit(home, &changes)?;
    Ok(true)
}

pub fn admit_rule(required: &[&str], supported: &BTreeSet<&str>) -> Result<(), OutsideError> {
    if required.iter().all(|action| supported.contains(action)) {
        Ok(())
    } else {
        Err(OutsideError::Unsupported)
    }
}
