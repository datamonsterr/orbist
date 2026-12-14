use orbist_domain::recovery::{EffectDecision, EffectOutcome, recover_effect};
use orbist_store::Scope;
use serde::{Deserialize, Serialize};

use crate::{
    Durable, ReplicaError,
    durable::{find, put},
};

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
}

pub fn effect(journal: &impl Durable, id: &str) -> Result<Option<EffectRecord>, ReplicaError> {
    find(journal, Scope::Effects, id)
}

pub fn perform(
    journal: &mut impl Durable,
    service: &mut impl ExternalService,
    id: &str,
    operation: &str,
) -> Result<String, EffectError> {
    let record = match effect(journal, id)? {
        None => {
            let record = EffectRecord {
                operation: operation.to_owned(),
                trail: vec![EffectPhase::Intent],
                result: None,
            };
            save(journal, id, &record)?;
            record
        }
        Some(record) if record.operation != operation => return Err(EffectError::Changed),
        Some(EffectRecord {
            result: Some(result),
            ..
        }) => return Ok(result),
        Some(record) if record.trail.last() == Some(&EffectPhase::Absent) => record,
        Some(_) => return Err(EffectError::Held),
    };
    let result = service.invoke(id, operation).ok_or(EffectError::Held)?;
    confirm(journal, id, record, result.clone())?;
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
                save(journal, id, &record)?;
            }
            Ok(())
        }
        (EffectDecision::PreserveSuccess, Some(result)) => {
            Ok(confirm(journal, id, record, result)?)
        }
        _ => Err(EffectError::Held),
    }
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
    journal.record(&[put(Scope::Effects, id, record, 0)?])
}
