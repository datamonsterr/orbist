use orbist_fleet::{
    CheckpointError, Coordinator, Durable, ReplicaError, checkpoint::checkout::Reservation,
};
use serde::{Deserialize, Serialize};

use super::{Journal, RunState, checkpoints, host, records};
use crate::{execution, journal};

#[derive(Serialize, Deserialize)]
pub(super) enum Restore {
    CheckoutBusy { at: u64, runs: Vec<String> },
    Copy(String),
}

pub(super) fn key(task: &str) -> String {
    orbist_trace::skip!("Stable lookup key for the last restore request");
    format!("desktop/restore/{task}")
}

/// Recover files into a separate directory, or rewind only the local conversation.
/// # Errors
/// Refuses stale requests, active tasks and incomplete checkpoint data.
pub fn restore_checkpoint(
    home: &mut Coordinator,
    data: &std::path::Path,
    task: &str,
    at: u64,
    rewind: bool,
) -> Result<(), CheckpointError> {
    orbist_trace::event!("checkpoint.restore_requested", "task":task, "rewind":rewind);
    let stale = || CheckpointError::Invalid("Checkpoint changed. Refresh the task record.".into());
    let mut run = host::run_of(home, task)?
        .filter(|run| matches!(run.state, RunState::Done | RunState::Failed))
        .ok_or_else(stale)?;
    let point = checkpoints::latest(home, &run)?
        .filter(|last| last.captured_at == at)
        .ok_or_else(stale)?;
    if rewind {
        if !matches!(journal::get(home,&key(task))?,Some(Restore::CheckoutBusy{at:offered,..}) if offered == at)
        {
            return Err(stale());
        }
        let turns = records::turns(home, task)?;
        let kept = &point.evidence.completed;
        if kept.len() > turns.len() || !kept.iter().zip(&turns).all(|(a, b)| a == &b.message) {
            return Err(stale());
        }
        let mut changes = vec![
            journal::delete(key(task)),
            journal::delete(checkpoints::restart_key(task)),
        ];
        for (i, turn) in turns.iter().enumerate().skip(kept.len()) {
            changes.push(journal::put(
                format!("desktop/rewound/{task}/{at}/{i}"),
                turn,
            )?);
            changes.push(journal::delete(format!("{}{task}/{i:010}", records::TURNS)));
        }
        if let Some(mut session) = execution::agent_session(&Journal(home), task)? {
            session.confirmed = None;
            changes.push(execution::session_change(task, &session)?);
        }
        run.detail = kept
            .last()
            .cloned()
            .unwrap_or_else(|| "Conversation rewound. Files unchanged.".into());
        changes.push(journal::put(format!("{}{task}", host::RUNS), &run)?);
        Journal(home).record(&changes)?;
        orbist_trace::event!("checkpoint.conversation_rewound","task":task);
        return Ok(());
    }
    let result = match Reservation::restore(&run.directory, None) {
        Err(CheckpointError::Busy(busy)) => {
            orbist_trace::event!("checkpoint.checkout_busy", "task":task, "count": busy.runs.len());
            Restore::CheckoutBusy {
                at,
                runs: busy.runs,
            }
        }
        Err(error) => return Err(error),
        Ok(_lease) => {
            let copy = tempfile::Builder::new()
                .prefix("recovered-")
                .tempdir_in(data)?;
            orbist_fleet::restore(&Journal(home), &point, copy.path())?;
            Restore::Copy(copy.keep().display().to_string())
        }
    };
    Journal(home).record(&[journal::put(key(task), &result)?])?;
    Ok(())
}

pub(super) fn notice(home: &Coordinator, task: &str) -> Result<Option<Restore>, ReplicaError> {
    orbist_trace::skip!("Read-only restore status for the card stack");
    journal::get(home, &key(task))
}
