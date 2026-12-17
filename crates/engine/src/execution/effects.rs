use crate::journal;
use orbist_domain::recovery::{EffectDecision, EffectOutcome, recover_effect};
use orbist_fleet::{Durable, ReplicaError};
use orbist_store::{Change, Record, Scope};
use serde::{Deserialize, Serialize};

pub trait ExternalService {
    fn invoke(&mut self, effect: &str, operation: &str) -> Option<String>;

    fn reconcile(&mut self, effect: &str) -> (EffectOutcome, Option<String>);
}

#[derive(Debug, thiserror::Error)]
pub enum EffectError {
    #[error("the effect journal is unavailable: {0}")]
    Journal(#[from] ReplicaError),
    #[error("the effect outcome is uncertain and held for reconciliation")]
    Held,
    #[error("the effect id already names another operation")]
    Changed,
    #[error("no such effect")]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EffectPhase {
    Intent,
    Absent,
    Confirmed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectRecord {
    pub operation: String,
    pub trail: Vec<EffectPhase>,
    pub result: Option<String>,
    #[serde(default)]
    pub retrying: bool,
}

impl EffectRecord {
    #[must_use]
    pub fn awaits_retry(&self) -> bool {
        self.result.is_none() && !self.retrying && self.trail.last() == Some(&EffectPhase::Absent)
    }
}

#[derive(Debug)]
#[must_use]
pub struct Committed {
    id: String,
    record: EffectRecord,
}

#[derive(Debug)]
pub enum Admission {
    Invoke(Committed),
    Recorded(String),
}

pub fn awaits_outcome(
    journal: &impl Durable,
    dependencies: &[String],
) -> Result<bool, ReplicaError> {
    for dependency in dependencies {
        if effect(journal, dependency)?.is_some_and(|record| record.result.is_none()) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn pending_effects(
    journal: &impl Durable,
    task: &str,
) -> Result<Vec<(String, String)>, ReplicaError> {
    orbist_trace::skip!(
        "Read only held effect identifiers and action names, never their arguments"
    );
    let mut pending = Vec::new();
    for row in journal.records(Scope::Effects)? {
        let record: EffectRecord = serde_json::from_value(row.value)?;
        if record.result.is_none()
            && !record.awaits_retry()
            && let Ok(operation) =
                serde_json::from_str::<orbist_policy::Operation>(&record.operation)
            && operation.task == task
        {
            pending.push((row.key, operation.action));
        }
    }
    Ok(pending)
}

pub fn effect(journal: &impl Durable, id: &str) -> Result<Option<EffectRecord>, ReplicaError> {
    journal
        .records(Scope::Effects)?
        .into_iter()
        .find(|record| record.key == id)
        .map(|record| serde_json::from_value(record.value))
        .transpose()
        .map_err(Into::into)
}

fn put(id: &str, record: &EffectRecord) -> Result<Change, ReplicaError> {
    Ok(Change::Put(Record {
        scope: Scope::Effects,
        key: id.to_owned(),
        updated_at: 0,
        value: serde_json::to_value(record)?,
    }))
}

pub(super) fn commit_intent(
    journal: &mut impl Durable,
    id: &str,
    operation: &str,
    alongside: &[Change],
) -> Result<Admission, EffectError> {
    let record = match effect(journal, id)? {
        None => {
            let record = EffectRecord {
                operation: operation.to_owned(),
                trail: vec![EffectPhase::Intent],
                result: None,
                retrying: false,
            };
            let mut changes = vec![put(id, &record)?];
            changes.extend_from_slice(alongside);
            journal.record(&changes)?;
            record
        }
        Some(record) if record.operation != operation => return Err(EffectError::Changed),
        Some(_) if !alongside.is_empty() => return Err(EffectError::Held),
        Some(EffectRecord {
            result: Some(result),
            ..
        }) => return Ok(Admission::Recorded(result)),
        Some(record) if record.awaits_retry() => {
            let record = EffectRecord {
                retrying: true,
                ..record
            };
            save(journal, id, &record)?;
            record
        }
        Some(_) => return Err(EffectError::Held),
    };
    Ok(Admission::Invoke(Committed {
        id: id.to_owned(),
        record,
    }))
}

pub fn invoke(
    journal: &mut impl Durable,
    service: &mut impl ExternalService,
    committed: Committed,
) -> Result<String, EffectError> {
    let Committed { id, record } = committed;
    let Some(result) = service.invoke(&id, &record.operation) else {
        orbist_trace::event!("effect.invoked", "effect": id, "success": false);
        return Err(EffectError::Held);
    };
    confirm(journal, &id, record, result.clone())?;
    orbist_trace::event!("effect.invoked", "effect": id, "success": true);
    Ok(result)
}

pub fn reconcile(
    journal: &mut impl Durable,
    service: &mut impl ExternalService,
    id: &str,
) -> Result<(), EffectError> {
    let mut record = effect(journal, id)?.ok_or(EffectError::Unknown)?;
    if record.result.is_some() {
        return Ok(());
    }
    let (outcome, result) = service.reconcile(id);
    match (recover_effect(outcome), result) {
        (EffectDecision::MayAttempt, _) => {
            if record.trail.last() != Some(&EffectPhase::Absent) {
                record.trail.push(EffectPhase::Absent);
            }
            record.retrying = false;
            save(journal, id, &record)?;
            orbist_trace::event!("effect.reconciled", "effect": id, "outcome": "absent");
            Ok(())
        }
        (EffectDecision::PreserveSuccess, Some(result)) => {
            confirm(journal, id, record, result)?;
            orbist_trace::event!("effect.reconciled", "effect": id, "outcome": "confirmed");
            Ok(())
        }
        _ => {
            journal.record(&[journal::put(unknown_key(id), &UNKNOWN_OUTCOME)?])?;
            orbist_trace::event!("effect.reconciled", "effect": id, "outcome": "held");
            Err(EffectError::Held)
        }
    }
}

pub(super) const UNKNOWN_OUTCOME: &str = "unknown outcome";

pub(super) fn unknown_key(id: &str) -> String {
    format!("unknown-outcome/{id}")
}

fn confirm(
    journal: &mut impl Durable,
    id: &str,
    mut record: EffectRecord,
    result: String,
) -> Result<(), ReplicaError> {
    record.trail.push(EffectPhase::Confirmed);
    record.result = Some(result);
    save(journal, id, &record)
}

fn save(journal: &mut impl Durable, id: &str, record: &EffectRecord) -> Result<(), ReplicaError> {
    journal.record(&[put(id, record)?, journal::delete(unknown_key(id))])
}
