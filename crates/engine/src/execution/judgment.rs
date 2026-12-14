use orbist_fleet::{Durable, ReplicaError};
use orbist_routing::judgment::residual;

use crate::{journal, work::spec_digest};

pub trait Judge {
    fn choose(&mut self, subject: &str, choices: &[&str]) -> Option<String>;
}

fn judgment_key(
    subject: &str,
    policy_revision: u64,
    tied: &[&str],
) -> Result<String, ReplicaError> {
    let fingerprint = serde_json::to_string(&(subject, policy_revision, tied))?;
    Ok(format!("judgment/{}", spec_digest(&fingerprint)))
}

pub fn judge<'a>(
    journal: &mut impl Durable,
    judge: &mut dyn Judge,
    subject: &str,
    policy_revision: u64,
    tied: &[&'a str],
) -> Result<Option<&'a str>, ReplicaError> {
    let key = judgment_key(subject, policy_revision, tied)?;
    let remembered: Option<String> = journal::read(journal, &key)?;
    let Some(judged) = residual(tied, remembered.as_deref(), |choices| {
        judge.choose(subject, choices)
    }) else {
        return Ok(None);
    };
    if judged.fresh {
        journal.record(&[journal::put(key, &judged.id)?])?;
    }
    Ok(Some(judged.id))
}
