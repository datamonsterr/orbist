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
    #[serde(default)]
    started_in: usize,
    resumed_in: usize,
    #[serde(default)]
    pub consecutive_recoveries: u8,
    #[serde(default)]
    pub recovery_state: RecoveryState,
}

impl Interrupted {
    pub(crate) fn interrupted_in(&self, start: usize) -> bool {
        orbist_trace::skip!("Pure predicate over a stored recovery record");
        !self.finished
            && self.started_in < start
            && self.resumed_in < start
            && may_auto_recover(self.recovery_state, self.consecutive_recoveries)
    }

    pub(crate) fn effective_state(&self, current: RecoveryState) -> RecoveryState {
        orbist_trace::skip!("Pure recovery state resolution");
        if self.finished {
            RecoveryState::Settled
        } else if self.recovery_state != RecoveryState::Interrupted {
            self.recovery_state
        } else {
            current
        }
    }

    fn recover(mut self, start: usize) -> Result<Change, ReplicaError> {
        orbist_trace::event!("recovery.charged", "task": self.task, "consecutive": self.consecutive_recoveries);
        self.resumed_in = start;
        self.consecutive_recoveries = self.consecutive_recoveries.saturating_add(1);
        journal::put(key(&self.task), &self)
    }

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

pub(crate) fn tracked(
    journal: &impl Durable,
    task: &str,
) -> Result<Option<Interrupted>, ReplicaError> {
    journal::read(journal, &key(task))
}

fn keep(journal: &mut impl Durable, known: &Interrupted) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(key(&known.task), known)?])
}

fn fresh(task: &str) -> Interrupted {
    orbist_trace::skip!("Pure default recovery record");
    Interrupted {
        task: task.to_owned(),
        point: None,
        finished: false,
        started_in: 0,
        resumed_in: 0,
        consecutive_recoveries: 0,
        recovery_state: RecoveryState::Interrupted,
    }
}

pub(crate) fn reset_attempt(
    journal: &impl Durable,
    task: &str,
    point: Option<String>,
) -> Result<Change, ReplicaError> {
    orbist_trace::event!("recovery.attempt_reset", "task": task);
    let mut attempt = fresh(task);
    attempt.started_in = service_starts(journal)?.len() - 1;
    attempt.point = point;
    journal::put(key(task), &attempt)
}

pub fn start_attempt(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    let known = tracked(journal, task)?;
    if known
        .as_ref()
        .is_some_and(|known| !known.finished && known.recovery_state == RecoveryState::Interrupted)
        && crate::desktop::working(journal, task)?
    {
        return Ok(());
    }
    journal.record(&[reset_attempt(journal, task, known.and_then(|a| a.point))?])?;
    orbist_trace::event!("recovery.attempt_started", "task": task);
    Ok(())
}

pub fn request_stop(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    orbist_trace::event!("recovery.stop_requested", "task": task);
    let mut known = tracked(journal, task)?.unwrap_or_else(|| fresh(task));
    known.recovery_state = RecoveryState::Stopped;
    keep(journal, &known)
}

pub fn save_point(journal: &mut impl Durable, task: &str, point: &str) -> Result<(), ReplicaError> {
    let mut known = match tracked(journal, task)? {
        Some(known) if !known.finished => known,
        _ => {
            let mut attempt = fresh(task);
            attempt.started_in = service_starts(journal)?.len() - 1;
            attempt
        }
    };
    known.point = Some(point.to_owned());
    keep(journal, &known)?;
    orbist_trace::event!("recovery.point_saved", "task": task);
    Ok(())
}

pub(crate) fn finish_change(
    journal: &impl Durable,
    task: &str,
) -> Result<Option<Change>, ReplicaError> {
    orbist_trace::event!("recovery.finished", "task": task);
    let Some(mut known) = tracked(journal, task)? else {
        return Ok(None);
    };
    known.finished = true;
    known.consecutive_recoveries = 0;
    journal::put(key(task), &known).map(Some)
}

pub fn finish_attempt(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    if let Some(change) = finish_change(journal, task)? {
        journal.record(&[change])?;
        orbist_trace::event!("recovery.attempt_finished", "task": task);
    }
    Ok(())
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
    orbist_trace::skip!("Read-only list of interrupted recoveries");
    let start = service_starts(journal)?.len() - 1;
    let held = super::held_assignments(journal)?;
    Ok(attempts(journal)?
        .into_iter()
        .filter(|known| known.interrupted_in(start) && !held.contains(&known.task))
        .collect())
}

pub(crate) fn recovery_change(
    journal: &impl Durable,
    task: &str,
    state: RecoveryState,
) -> Result<Result<Change, RecoveryState>, ReplicaError> {
    orbist_trace::event!("recovery.change_evaluated", "task": task);
    let known = tracked(journal, task)?.unwrap_or_else(|| fresh(task));
    let state = known.effective_state(state);
    if !may_auto_recover(state, known.consecutive_recoveries) {
        return Ok(Err(state));
    }
    Ok(Ok(known.recover(service_starts(journal)?.len() - 1)?))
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
