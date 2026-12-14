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
}

#[derive(Serialize, Deserialize)]
struct EffectRecord {
    operation: String,
    result: Option<String>,
}

pub fn perform(
    journal: &mut impl Durable,
    service: &mut impl ExternalService,
    effect: &str,
    operation: &str,
) -> Result<String, EffectError> {
    let prior: Option<EffectRecord> = find(journal, Scope::Effects, effect)?;
    let outcome = match prior {
        None => {
            settle(journal, effect, operation, None)?;
            None
        }
        Some(record) if record.operation != operation => return Err(EffectError::Changed),
        Some(EffectRecord {
            result: Some(result),
            ..
        }) => return Ok(result),
        Some(_) => Some(service.reconcile(effect)),
    };
    let result = match outcome {
        None => service.invoke(effect, operation),
        Some((outcome, result)) => match recover_effect(outcome) {
            EffectDecision::MayAttempt => service.invoke(effect, operation),
            EffectDecision::PreserveSuccess => result,
            EffectDecision::HoldForReconciliation => None,
        },
    }
    .ok_or(EffectError::Held)?;
    settle(journal, effect, operation, Some(result.clone()))?;
    Ok(result)
}

fn settle(
    journal: &mut impl Durable,
    effect: &str,
    operation: &str,
    result: Option<String>,
) -> Result<(), ReplicaError> {
    let record = EffectRecord {
        operation: operation.to_owned(),
        result,
    };
    journal.record(&[put(Scope::Effects, effect, &record, 0)?])
}
