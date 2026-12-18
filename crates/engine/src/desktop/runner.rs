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

pub(crate) fn run_key(rule: u64, occurrence: &str) -> String {
    orbist_trace::skip!("Journal key shared by schedule and inbox commits");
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
    orbist_trace::skip!("Pure calendar lookup for preview and runner");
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
    let (hour, minute) = rule.when.split_once(" at ")?.1.split_once(':')?;
    let hour = hour.parse().ok()?;
    let minute = minute.parse().ok()?;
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
        if rule.approved.is_none() || (events.is_empty() && !rule.when.starts_with("every ")) {
            continue;
        }
        let paused: Option<bool> = journal::get(home, &format!("{PAUSES}{}", rule.id))?;
        let mut changes = Vec::new();
        if !held && paused != Some(true) {
            let due = due(home, &rule, now, events)?;
            for (occurrence, at) in due {
                let required = rule.requirements();
                if !declaration_matches(home, &rule) || !supported(home, rule.project, &required)? {
                    break;
                }
                let run = RuleRun {
                    rule: rule.id,
                    at,
                    task: start(home, &rule, &occurrence)?,
                    note: Some("Scheduled by approved automation".into()),
                    occurrence,
                };
                if let Some(task) = &run.task
                    && !super::runs(home)?.iter().any(|known| known.task == task.0)
                {
                    if !required.is_empty() {
                        changes.push(journal::put(
                            format!("desktop/rule-actions/{}", task.0),
                            &required,
                        )?);
                    }
                    changes.extend(super::host::queue_changes(&task.0, None)?);
                }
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

pub fn rule_paused(home: &Coordinator, id: u64) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only rule pause flag");
    Ok(journal::get(home, &format!("{PAUSES}{id}"))?.unwrap_or_default())
}

#[must_use]
pub fn next_run(rule: &Rule, now: u64) -> Option<String> {
    orbist_trace::skip!("Read-only calendar preview");
    (1..=9)
        .find_map(|day| latest_due(rule, now, now + day * 86_400_000))
        .and_then(|at| {
            Timestamp::from_millisecond(i64::try_from(at).ok()?)
                .ok()?
                .in_tz(&rule.zone)
                .ok()
        })
        .map(|at| at.strftime("%Y-%m-%d %H:%M %Z").to_string())
}

#[must_use]
pub fn default_branch(folder: &std::path::Path) -> String {
    orbist_trace::skip!("Read-only Git default branch lookup");
    work::git(
        folder,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )
    .ok()
    .and_then(|name| name.trim().strip_prefix("origin/").map(str::to_owned))
    .unwrap_or_else(|| "main".into())
}

impl Rule {
    #[must_use]
    pub fn declared(&self) -> String {
        orbist_trace::skip!("Render the exact text displayed for approval");
        if self.only_if.is_empty() {
            format!("When {}, {}", self.when, self.what)
        } else {
            format!(
                "When {}, {} Only if {}.",
                self.when, self.what, self.only_if
            )
        }
    }
}

#[must_use]
pub fn declaration_matches(home: &Coordinator, rule: &Rule) -> bool {
    orbist_trace::skip!("Approval text and repository contents are private");
    let text = rule.declared();
    if rule.what.trim().is_empty() || rule.approved.as_ref() != Some(&text) {
        return false;
    }
    let Some(id) = rule.project else { return true };
    let Some(project) = super::all_projects(home)
        .ok()
        .and_then(|items| items.into_iter().find(|p| p.id.0 == id))
    else {
        return false;
    };
    let folder = &project.folder;
    let branch = default_branch(folder);
    let file = format!(".orbist/rules/{}.txt", rule.id);
    let object = format!("refs/heads/{branch}:{file}");
    work::git_bytes(folder, &["cat-file", "blob", &object])
        .is_ok_and(|blob| blob == text.as_bytes())
        && std::fs::read(folder.join(file)).is_ok_and(|copy| copy == text.as_bytes())
}

impl Rule {
    fn requirements(&self) -> Vec<&str> {
        orbist_trace::skip!("Read required actions without exposing the rule body");
        self.what
            .lines()
            .filter_map(|line| line.strip_prefix("Requires:"))
            .flat_map(|list| list.split(','))
            .map(str::trim)
            .collect()
    }
}

pub(super) fn supported(
    home: &Coordinator,
    project: Option<u64>,
    required: &[&str],
) -> Result<bool, ReplicaError> {
    orbist_trace::skip!(
        "Validate the complete action list against current placement before dispatch"
    );
    if required.is_empty() {
        return Ok(true);
    }
    if let Some(id) = project
        && let orbist_protocol::fleet::Placement::Worker(node) =
            super::fleet::placement(home, ProjectId(id))?
    {
        let capabilities = home.capabilities(&node);
        return Ok(
            work::admit_rule(required, &capabilities.iter().map(String::as_str).collect()).is_ok(),
        );
    }
    Ok(work::admit_rule(required, &["ask"].into_iter().collect()).is_ok())
}
