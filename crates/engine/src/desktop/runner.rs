use jiff::{Timestamp, ToSpan, civil::Weekday};
use orbist_domain::{
    projects::{NavigationTarget, ProjectId},
    tasks::TaskId,
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{Capture, Command, RequestId};
use serde::{Deserialize, Serialize};

use super::{Rule, rules};
use crate::{journal, work};

const ACTOR: &str = "automation";
const CURSORS: &str = "desktop/rule-cursor/";
const PAUSES: &str = "desktop/rule-paused/";
const RUNS: &str = "desktop/rule-run/";
const DAYS: [(&str, Weekday); 7] = [
    ("Monday", Weekday::Monday),
    ("Tuesday", Weekday::Tuesday),
    ("Wednesday", Weekday::Wednesday),
    ("Thursday", Weekday::Thursday),
    ("Friday", Weekday::Friday),
    ("Saturday", Weekday::Saturday),
    ("Sunday", Weekday::Sunday),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleEvent {
    pub name: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleRun {
    pub rule: u64,
    pub at: u64,
    pub occurrence: String,
    pub task: Option<TaskId>,
    pub note: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error(transparent)]
    Journal(#[from] ReplicaError),
    #[error(transparent)]
    Work(#[from] work::SubmitError),
}

fn commit(home: &mut Coordinator, changes: &[orbist_store::Change]) -> Result<(), ReplicaError> {
    home.commit_with(None, changes)
        .map_err(|_| ReplicaError::Unreplicated)
}

pub fn pause_runner_rule(
    home: &mut Coordinator,
    rule: u64,
    paused: bool,
) -> Result<(), ReplicaError> {
    let change = journal::put(format!("{PAUSES}{rule}"), &paused)?;
    commit(home, &[change])?;
    orbist_trace::event!("rule.paused", "rule": rule, "paused": paused);
    Ok(())
}

fn run_key(rule: u64, occurrence: &str) -> String {
    format!("{RUNS}{rule:020}/{occurrence}")
}

pub fn rule_runs(home: &Coordinator, rule: u64) -> Result<Vec<RuleRun>, ReplicaError> {
    let mut runs: Vec<RuleRun> = journal::list(home, &format!("{RUNS}{rule:020}/"))?;
    runs.sort_by_key(|run| run.at);
    Ok(runs)
}

pub fn note_run(
    home: &mut Coordinator,
    rule: u64,
    at: u64,
    note: &str,
) -> Result<(), ReplicaError> {
    let Some(run) = rule_runs(home, rule)?.into_iter().find(|run| run.at == at) else {
        return Ok(());
    };
    let key = run_key(rule, &run.occurrence);
    let noted = RuleRun {
        note: Some(note.to_owned()),
        ..run
    };
    let change = journal::put(key, &noted)?;
    commit(home, &[change])
}

fn latest_due(rule: &Rule, after: u64, now: u64) -> Option<u64> {
    let every = rule.when.strip_prefix("every ")?;
    let every = every.split(" at ").next()?;
    let weekday = DAYS.iter().find(|(name, _)| *name == every);
    if weekday.is_none() && every != "day" {
        return None;
    }
    let today = Timestamp::from_millisecond(i64::try_from(now).ok()?)
        .ok()?
        .in_tz(&rule.zone)
        .ok()?
        .date();
    let hour = i8::try_from(rule.minutes / 60).ok()?;
    let minute = i8::try_from(rule.minutes % 60).ok()?;
    (0..=7_i64).find_map(|back| {
        let date = today.checked_sub(back.days()).ok()?;
        if weekday.is_some_and(|(_, day)| date.weekday() != *day) {
            return None;
        }
        let at = date.at(hour, minute, 0, 0).in_tz(&rule.zone).ok()?;
        let at = u64::try_from(at.timestamp().as_millisecond()).ok()?;
        (at > after && at <= now).then_some(at)
    })
}

fn due(
    home: &Coordinator,
    rule: &Rule,
    now: u64,
    events: &[RuleEvent],
) -> Result<Vec<(String, u64)>, ReplicaError> {
    let cursor: Option<u64> = journal::get(home, &format!("{CURSORS}{}", rule.id))?;
    let known = rule_runs(home, rule.id)?;
    let scheduled = cursor
        .and_then(|after| latest_due(rule, after, now))
        .map(|at| (at.to_string(), at));
    let heard = events
        .iter()
        .filter(|event| event.name == rule.when)
        .map(|event| (format!("event-{}", event.id), now));
    Ok(scheduled
        .into_iter()
        .chain(heard)
        .filter(|(occurrence, _)| known.iter().all(|run| run.occurrence != *occurrence))
        .collect())
}

fn start(
    home: &mut Coordinator,
    rule: &Rule,
    occurrence: &str,
) -> Result<Option<TaskId>, RunnerError> {
    let text = if rule.only_if.is_empty() {
        rule.what.clone()
    } else {
        format!("{} Only if {}", rule.what, rule.only_if)
    };
    let command = Command::Ask {
        request: RequestId(format!("rule/{}/{occurrence}", rule.id)),
        target: rule.project.map_or(NavigationTarget::Global, |project| {
            NavigationTarget::Project(ProjectId(project))
        }),
        capture: Capture::Typed(text),
    };
    Ok(work::submit(home, ACTOR, &command)?.map(|submitted| submitted.task))
}

pub fn run_rules(
    home: &mut Coordinator,
    now: u64,
    events: &[RuleEvent],
) -> Result<Vec<RuleRun>, RunnerError> {
    let held = work::all_paused(home)?;
    let mut ran = Vec::new();
    for rule in rules(home)? {
        if rule.approved.is_none() {
            continue;
        }
        let paused: Option<bool> = journal::get(home, &format!("{PAUSES}{}", rule.id))?;
        let mut changes = Vec::new();
        if !held && paused != Some(true) {
            for (occurrence, at) in due(home, &rule, now, events)? {
                let run = RuleRun {
                    rule: rule.id,
                    at,
                    task: start(home, &rule, &occurrence)?,
                    note: None,
                    occurrence,
                };
                changes.push(journal::put(run_key(rule.id, &run.occurrence), &run)?);
                orbist_trace::event!(
                    "rule.triggered",
                    "rule": rule.id,
                    "occurrence": run.occurrence,
                    "task": run.task.as_ref().map(|t| t.0.as_str()),
                );
                ran.push(run);
            }
        }
        changes.push(journal::put(format!("{CURSORS}{}", rule.id), &now)?);
        commit(home, &changes)?;
    }
    Ok(ran)
}
