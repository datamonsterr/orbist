use std::{io, path::Path};

use orbist_fleet::{Coordinator, ReplicaError};
use orbist_store::Change;
use serde::{Deserialize, Serialize};

use super::{spec::content_digest, turns::git_bytes};
use crate::journal;

#[derive(Debug, thiserror::Error)]
pub enum RuleError {
    #[error("the default branch does not declare that rule: {0}")]
    Repository(#[from] io::Error),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Schedule {
    id: String,
    every: u64,
    next: u64,
    paused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Run {
    rule: String,
    at: u64,
}

const SCHEDULE: &str = "schedule/";
const RUN: &str = "schedule-run/";
const PAUSED: &str = "schedule-pause";

fn schedule_change(schedule: &Schedule) -> Result<Change, ReplicaError> {
    journal::put(format!("{SCHEDULE}{}", schedule.id), schedule)
}

fn commit(home: &mut Coordinator, changes: &[Change]) -> Result<(), ReplicaError> {
    home.commit_with(None, changes)
        .map_err(|_| ReplicaError::Unreplicated)
}

fn schedules(home: &Coordinator) -> Result<Vec<Schedule>, ReplicaError> {
    let mut found = journal::list::<Schedule>(home, SCHEDULE)?;
    found.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(found)
}

pub fn pause_once(home: &mut Coordinator, receipt: &str) -> Result<(), ReplicaError> {
    orbist_trace::event!("automation.pause_requested");
    let key = format!("schedule-pause-receipt/{receipt}");
    if journal::get::<bool>(home, &key)?.is_none() {
        commit(
            home,
            &[
                journal::put(PAUSED.to_owned(), &true)?,
                journal::put(key, &true)?,
            ],
        )?;
    }
    Ok(())
}

pub fn all_paused(home: &Coordinator) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only global pause flag");
    Ok(journal::get(home, PAUSED)?.unwrap_or_default())
}

pub fn schedule(
    home: &mut Coordinator,
    id: &str,
    every: u64,
    now: u64,
) -> Result<(), ReplicaError> {
    let every = every.max(1);
    let change = schedule_change(&Schedule {
        id: id.to_owned(),
        every,
        next: now.saturating_add(every),
        paused: false,
    })?;
    commit(home, &[change])
}

pub fn pause_rule(home: &mut Coordinator, id: &str, paused: bool) -> Result<(), ReplicaError> {
    let Some(known) = journal::get::<Schedule>(home, &format!("{SCHEDULE}{id}"))? else {
        return Ok(());
    };
    let change = schedule_change(&Schedule { paused, ..known })?;
    commit(home, &[change])
}

pub fn pause_all(home: &mut Coordinator, paused: bool) -> Result<(), ReplicaError> {
    let change = journal::put(PAUSED.to_owned(), &paused)?;
    commit(home, &[change])?;
    orbist_trace::event!("automation.pause_changed", "paused": paused);
    Ok(())
}

pub fn tick(home: &mut Coordinator, now: u64) -> Result<Vec<String>, ReplicaError> {
    let held = all_paused(home)?;
    let mut changes = Vec::new();
    let mut ran = Vec::new();
    for mut known in schedules(home)? {
        if known.next > now {
            continue;
        }
        let latest = known.next + (now - known.next) / known.every * known.every;
        if !held && !known.paused {
            let run = Run {
                rule: known.id.clone(),
                at: latest,
            };
            changes.push(journal::put(
                format!("{RUN}{latest:020}/{}", run.rule),
                &run,
            )?);
            ran.push(format!("{}@{latest}", run.rule));
        }
        known.next = latest.saturating_add(known.every);
        changes.push(schedule_change(&known)?);
    }
    commit(home, &changes)?;
    Ok(ran)
}

pub fn preview(home: &Coordinator) -> Result<Vec<String>, ReplicaError> {
    let held = all_paused(home)?;
    Ok(schedules(home)?
        .into_iter()
        .map(|known| {
            if held || known.paused {
                format!("{} paused", known.id)
            } else {
                format!("{}@{}", known.id, known.next)
            }
        })
        .collect())
}

pub fn run_history(home: &Coordinator) -> Result<Vec<String>, ReplicaError> {
    let mut runs = journal::entries::<Run>(home, RUN)?;
    runs.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(runs
        .into_iter()
        .map(|(_, run)| format!("{}@{}", run.rule, run.at))
        .collect())
}

pub struct DeclaredRule<'a> {
    pub repository: &'a Path,
    pub branch: &'a str,
    pub file: &'a str,
}

impl DeclaredRule<'_> {
    fn key(&self) -> String {
        format!(
            "rule-approval/{}/{}/{}",
            self.repository.display(),
            self.branch,
            self.file
        )
    }

    fn blob(&self) -> io::Result<Vec<u8>> {
        orbist_trace::skip!("Rule contents are private repository data");
        let object = format!("refs/heads/{}:{}", self.branch, self.file);
        git_bytes(self.repository, &["cat-file", "blob", &object])
    }
}

pub fn approve_rule(home: &mut Coordinator, rule: &DeclaredRule<'_>) -> Result<(), RuleError> {
    orbist_trace::skip!("Keep private rule approval contents out of traces");
    let digest = content_digest(&rule.blob()?);
    let change = journal::put(rule.key(), &digest)?;
    Ok(commit(home, &[change])?)
}

pub fn effective_rule(
    home: &Coordinator,
    rule: &DeclaredRule<'_>,
) -> Result<Option<String>, RuleError> {
    orbist_trace::skip!("Read-only comparison of private rule contents");
    let blob = rule.blob()?;
    let approved: Option<String> = journal::get(home, &rule.key())?;
    if approved != Some(content_digest(&blob)) {
        return Ok(None);
    }
    Ok(String::from_utf8(blob).ok())
}
