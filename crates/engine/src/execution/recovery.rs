use orbist_domain::recovery::{RecoveryState, may_auto_recover};
use orbist_fleet::{Durable, ReplicaError};
use orbist_store::Change;
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interrupted {
    pub task: String,
    pub point: Option<String>,
    pub finished: bool,
    resumed_in: usize,
    #[serde(default)]
    pub consecutive_recoveries: u8,
    #[serde(default)]
    pub recovery_state: RecoveryState,
}

impl Interrupted {
    #[must_use]
    pub fn resumed_from(&self) -> String {
        match &self.point {
            Some(point) => format!("{}:{point}", self.task),
            None => self.task.clone(),
        }
    }
}

const TASKS: &str = "recovery/task/";
const STARTS: &str = "recovery/starts";

fn key(task: &str) -> String {
    format!("{TASKS}{task}")
}

fn tracked(journal: &impl Durable, task: &str) -> Result<Option<Interrupted>, ReplicaError> {
    journal::read(journal, &key(task))
}

fn keep(journal: &mut impl Durable, known: &Interrupted) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(key(&known.task), known)?])
}

fn fresh(task: &str) -> Interrupted {
    Interrupted {
        task: task.to_owned(),
        point: None,
        finished: false,
        resumed_in: 0,
        consecutive_recoveries: 0,
        recovery_state: RecoveryState::Interrupted,
    }
}

pub(crate) fn clear_attempt(task: &str) -> Change {
    journal::delete(key(task))
}

pub fn start_attempt(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    if tracked(journal, task)?.is_some_and(|known| !known.finished) {
        return Ok(());
    }
    keep(journal, &fresh(task))
}

pub fn request_stop(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    let mut known = tracked(journal, task)?.unwrap_or_else(|| fresh(task));
    known.recovery_state = RecoveryState::Stopped;
    keep(journal, &known)
}

pub fn save_point(journal: &mut impl Durable, task: &str, point: &str) -> Result<(), ReplicaError> {
    start_attempt(journal, task)?;
    match tracked(journal, task)? {
        Some(known) => keep(
            journal,
            &Interrupted {
                point: Some(point.to_owned()),
                ..known
            },
        ),
        None => Ok(()),
    }
}

pub fn finish_attempt(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    match tracked(journal, task)? {
        Some(known) => keep(
            journal,
            &Interrupted {
                finished: true,
                consecutive_recoveries: 0,
                ..known
            },
        ),
        None => Ok(()),
    }
}

pub fn attempts(journal: &impl Durable) -> Result<Vec<Interrupted>, ReplicaError> {
    journal::scan(journal, TASKS)
}

pub fn service_starts(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    let restarts: Vec<String> = journal::read(journal, STARTS)?.unwrap_or_default();
    Ok(std::iter::once("initial".to_owned())
        .chain(restarts)
        .collect())
}

pub fn record_start(journal: &mut impl Durable, cause: &str) -> Result<(), ReplicaError> {
    let mut restarts: Vec<String> = journal::read(journal, STARTS)?.unwrap_or_default();
    restarts.push(cause.to_owned());
    journal.record(&[journal::put(STARTS.to_owned(), &restarts)?])
}

pub fn interrupted(journal: &impl Durable) -> Result<Vec<Interrupted>, ReplicaError> {
    let start = service_starts(journal)?.len() - 1;
    // A service restart must not bypass a pool hold or spend its recovery budget.
    let held = super::held_assignments(journal)?;
    Ok(attempts(journal)?
        .into_iter()
        .filter(|known| {
            !known.finished
                && !held.contains(&known.task)
                && known.resumed_in < start
                && may_auto_recover(known.recovery_state, known.consecutive_recoveries)
        })
        .collect())
}

// Commit this change alongside the queued run so another crash cannot charge it twice.
pub(crate) fn recovery_change(
    journal: &impl Durable,
    task: &str,
    state: RecoveryState,
) -> Result<Result<Change, RecoveryState>, ReplicaError> {
    let mut known = tracked(journal, task)?.unwrap_or_else(|| fresh(task));
    let state = if known.finished {
        RecoveryState::Settled
    } else if known.recovery_state != RecoveryState::Interrupted {
        known.recovery_state
    } else {
        state
    };
    if !may_auto_recover(state, known.consecutive_recoveries) {
        return Ok(Err(state));
    }
    known.resumed_in = service_starts(journal)?.len() - 1;
    known.consecutive_recoveries += 1;
    Ok(Ok(journal::put(key(task), &known)?))
}

pub fn dispatch_recovery(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    if let Ok(change) = recovery_change(journal, task, RecoveryState::Interrupted)? {
        journal.record(&[change])?;
    }
    Ok(())
}

pub fn resumed(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    Ok(attempts(journal)?
        .iter()
        .filter(|known| known.resumed_in > 0)
        .map(Interrupted::resumed_from)
        .collect())
}

pub fn interrupted_point(journal: &impl Durable, task: &str) -> Result<String, ReplicaError> {
    Ok(tracked(journal, task)?
        .and_then(|known| known.point)
        .unwrap_or_default())
}
