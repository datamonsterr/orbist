use orbist_fleet::{Durable, ReplicaError};

use super::effects::{EffectError, effect};
use orbist_store::Scope;

use super::scrub::{Scrubbed, Scrubber};
use crate::journal;

pub trait Hook {
    fn before(&mut self, operation: &str) -> Result<(), String>;

    fn after(&mut self, operation: &str, result: &str) -> Result<(), String>;
}

#[derive(Debug, thiserror::Error)]
pub enum HookError<E: std::error::Error> {
    #[error("a hook vetoed the operation")]
    Vetoed(Scrubbed),
    #[error(transparent)]
    Effect(E),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn failure_key(id: &str) -> String {
    format!("hook-failure/{id}")
}

pub fn post_failures(journal: &impl Durable, id: &str) -> Result<Vec<String>, ReplicaError> {
    let key = failure_key(id);
    journal
        .records(Scope::Engine)?
        .into_iter()
        .filter(|record| record.key == key)
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .collect()
}

pub fn bracket<J: Durable, E: std::error::Error + From<EffectError>>(
    journal: &mut J,
    scrubber: &Scrubber,
    hook: &mut impl Hook,
    id: &str,
    operation: &str,
    execute: impl FnOnce(&mut J) -> Result<String, E>,
) -> Result<String, HookError<E>> {
    if let Some(result) = effect(journal, id)?.and_then(|record| record.result) {
        return Ok(result);
    }
    hook.before(operation)
        .map_err(|reason| HookError::Vetoed(scrubber.text(&reason)))?;
    let result = execute(journal).map_err(HookError::Effect)?;
    if let Err(failure) = hook.after(operation, &result) {
        let note = scrubber.text(&failure);
        journal.record(&[journal::put(failure_key(id), note.value())?])?;
    }
    Ok(result)
}
