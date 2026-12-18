use orbist_domain::tasks::AttemptId;
use orbist_fleet::{
    Checkpoint, CheckpointError, Coordinator, Durable, RECOVERY_TARGET, ReplicaError, TurnEvidence,
    Unsent, capture, unsent,
};
use serde::{Deserialize, Serialize};

use super::{Journal, Run, RunState, host::task_of, records::turns, runs};
use crate::{execution, journal};

const LAGS: &str = "desktop/checkpoint-lag/";

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error(transparent)]
    Checkpoint(#[from] CheckpointError),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Lag {
    last: Option<u64>,
    worst: u64,
    misses: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryView {
    pub task: String,
    pub confirmed_at: Option<u64>,
    pub completed: Vec<String>,
    pub unsent: Vec<String>,
    pub behind_ms: u64,
    pub lag_ms: Option<u64>,
    pub worst_ms: u64,
    pub misses: u32,
    pub provider_session: Option<String>,
    pub held: Option<String>,
    pub missing: Vec<String>,
}

impl RecoveryView {
    #[must_use]
    pub fn late(&self) -> bool {
        self.behind_ms > target()
    }
}

fn target() -> u64 {
    u64::try_from(RECOVERY_TARGET.as_millis()).unwrap_or(u64::MAX)
}

fn attempt(run: &Run) -> AttemptId {
    AttemptId(run.task.clone())
}

pub(super) fn latest(
    home: &mut Coordinator,
    run: &Run,
) -> Result<Option<Checkpoint>, ReplicaError> {
    orbist_trace::skip!("Checkpoint reads do not change recovery state");
    Checkpoint::latest(&Journal(home), &attempt(run))
}

#[derive(Serialize, Deserialize)]
pub(super) enum Restart {
    Pending {
        at: u64,
        session: String,
        account: String,
    },
    Restored(u64),
}

pub(super) fn restart_key(task: &str) -> String {
    format!("desktop/restart/{task}")
}

pub(super) fn restart_source(
    home: &mut Coordinator,
    run: &Run,
) -> Result<Option<Restart>, ReplicaError> {
    Ok(latest(home, run)?.and_then(|last| {
        let session = last.evidence.provider_session.filter(|id| !id.is_empty())?;
        Some(Restart::Pending {
            at: last.captured_at,
            session,
            account: run.account.clone(),
        })
    }))
}

pub(super) fn confirm_restart(
    home: &mut Coordinator,
    run: &Run,
    resumed: Option<&str>,
) -> Result<(), ReplicaError> {
    let key = restart_key(&run.task);
    if let Some(Restart::Pending {
        at,
        session,
        account,
    }) = journal::get(home, &key)?
    {
        let restored = Some(session.as_str()) == resumed && account == run.account;
        let change = if restored {
            journal::put(key, &Restart::Restored(at))?
        } else {
            journal::delete(key)
        };
        Journal(home).record(&[change])?;
        orbist_trace::event!(
            "checkpoint.restart_confirmed",
            "task": run.task,
            "restored": restored,
            "checkpoint_at": at,
        );
    }
    Ok(())
}

pub fn checkpoint_result(home: &mut Coordinator, run: &Run) -> Result<Option<u64>, ReplicaError> {
    orbist_trace::skip!("Read-only check for work at risk before stopping an attempt");
    Ok(latest(home, run)?
        .filter(|c| {
            !c.evidence.completed.is_empty()
                || !c.evidence.tool_results.is_empty()
                || !c.evidence.artifacts.is_empty()
                || !c.files.is_empty()
                || !c.deleted.is_empty()
                || !c.staged.is_empty()
                || !c.staged_deletions.is_empty()
        })
        .map(|c| c.captured_at))
}

pub fn recovery_summary(
    home: &mut Coordinator,
    run: &Run,
    now: u64,
) -> Result<orbist_protocol::RecoveryView, CaptureError> {
    let last = latest(home, run)?;
    let lag: Lag = journal::get(home, &format!("{LAGS}{}", run.task))?.unwrap_or_default();
    let restored_from = match journal::get(home, &restart_key(&run.task))? {
        Some(Restart::Restored(at)) => Some(at),
        _ => None,
    };
    let behind_ms = if run.state == RunState::Working {
        oldest_age(&unsent(&run.directory, last.as_ref())?, now)
    } else {
        0
    };
    Ok(orbist_protocol::RecoveryView {
        confirmed_at: last.map(|last| last.captured_at),
        behind_ms,
        lag_ms: lag.last,
        misses: u64::from(lag.misses),
        restored_from,
    })
}

fn oldest_age(changes: &[Unsent], now: u64) -> u64 {
    changes
        .iter()
        .map(|change| now.saturating_sub(change.changed_at))
        .max()
        .unwrap_or_default()
}

pub(super) fn evidence(home: &mut Coordinator, run: &Run) -> Result<TurnEvidence, ReplicaError> {
    orbist_trace::skip!("Read-only checkpoint assembly, capture records the write");
    let turns = turns(home, &run.task)?;
    let objective = task_of(home, &run.task)?.map_or_else(String::new, |task| task.input);
    let provider_session =
        execution::agent_session(&Journal(home), &run.task)?.and_then(|held| held.confirmed);
    Ok(TurnEvidence {
        attempt: attempt(run),
        objective,
        acceptance: crate::work::criteria(home, &orbist_domain::tasks::TaskId(run.task.clone()))?,
        completed: turns.iter().map(|turn| turn.message.clone()).collect(),
        tool_results: turns
            .iter()
            .flat_map(|turn| &turn.calls)
            .map(|call| {
                let ended = if call.failed { "failed" } else { "ran" };
                format!("{} {ended}", call.tool)
            })
            .collect(),
        provider_session,
        artifacts: Vec::new(),
    })
}

pub fn capture_run(home: &mut Coordinator, run: &Run, now: u64) -> Result<bool, CaptureError> {
    let last = latest(home, run)?;
    let changes = unsent(&run.directory, last.as_ref())?;
    let evidence = evidence(home, run)?;
    if changes.is_empty() && last.as_ref().is_some_and(|last| last.evidence == evidence) {
        return Ok(false);
    }
    let has_session = evidence.provider_session.is_some();
    capture(&run.directory, evidence, &mut Journal(home), now)?;
    let mut lag_ms = None;
    if last.is_some() && !changes.is_empty() {
        let key = format!("{LAGS}{}", run.task);
        let mut lag: Lag = journal::read(&Journal(home), &key)?.unwrap_or_default();
        let taken = oldest_age(&changes, now);
        lag_ms = Some(taken);
        lag.last = Some(taken);
        lag.worst = lag.worst.max(taken);
        lag.misses += u32::from(taken > target());
        Journal(home).record(&[journal::put(key, &lag)?])?;
    }
    orbist_trace::event!(
        "checkpoint.captured",
        "task": run.task,
        "changed_files": changes.len(),
        "has_session": has_session,
        "lag_ms": lag_ms,
    );
    Ok(true)
}

pub fn capture_runs(home: &mut Coordinator, now: u64) -> Result<Vec<String>, ReplicaError> {
    let mut failures = Vec::new();
    for run in runs(home)? {
        if run.state == RunState::Working
            && let Err(error) = capture_run(home, &run, now)
        {
            orbist_trace::event!(
                "checkpoint.failed",
                "task": run.task,
                "error": error.to_string(),
            );
            failures.push(format!("{}: {error}", run.task));
        }
    }
    Ok(failures)
}

pub fn recovery_view(
    home: &mut Coordinator,
    run: &Run,
    now: u64,
) -> Result<RecoveryView, CaptureError> {
    let last = latest(home, run)?;
    let changes = unsent(&run.directory, last.as_ref())?;
    let lag: Lag =
        journal::read(&Journal(home), &format!("{LAGS}{}", run.task))?.unwrap_or_default();
    let held = execution::held_reason(&Journal(home), &run.task)?;
    let provider_session = last
        .as_ref()
        .and_then(|last| last.evidence.provider_session.clone());
    let mut missing = Vec::new();
    if last.is_none() {
        missing.push("a confirmed copy".to_owned());
    }
    if provider_session.is_none() {
        missing.push("a provider session".to_owned());
    }
    Ok(RecoveryView {
        task: run.task.clone(),
        confirmed_at: last.as_ref().map(|last| last.captured_at),
        completed: last.map_or_else(Vec::new, |last| last.evidence.completed),
        behind_ms: oldest_age(&changes, now),
        unsent: changes.into_iter().map(|change| change.path).collect(),
        lag_ms: lag.last,
        worst_ms: lag.worst,
        misses: lag.misses,
        provider_session,
        held,
        missing,
    })
}
