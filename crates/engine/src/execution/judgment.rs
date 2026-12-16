use orbist_fleet::{Durable, ReplicaError};
use orbist_routing::judgment::residual;

use crate::{journal, work::spec_digest};

pub mod provider;

pub trait Judge {
    fn session(&self) -> Option<&str> {
        orbist_trace::skip!("The default judge has no session to report");
        None
    }

    fn legacy_worker_judgment(&self) -> bool {
        true
    }

    fn cache_scope(&self) -> Option<String> {
        None
    }

    fn tiers_enabled(&self) -> bool {
        true
    }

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
    let scoped = judge
        .cache_scope()
        .map(|scope| serde_json::to_string(&(scope, subject)))
        .transpose()?;
    let key = judgment_key(scoped.as_deref().unwrap_or(subject), policy_revision, tied)?;
    let remembered: Option<String> = journal::read(journal, &key)?;
    let Some(judged) = residual(tied, remembered.as_deref(), |choices| {
        judge.choose(subject, choices)
    }) else {
        return Ok(None);
    };
    if judged.fresh {
        journal.record(&[journal::put(key, &judged.id)?])?;
    }
    if tied.len() > 1 {
        orbist_trace::event!("judgment.resolved", "session": judge.session(), "candidates": tied.len(),
            "source": if judged.fresh { "provider" } else if remembered.as_deref() == Some(judged.id) { "cache" } else { "fallback" });
    }
    Ok(Some(judged.id))
}
