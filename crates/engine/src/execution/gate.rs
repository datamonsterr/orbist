use orbist_fleet::{
    Admission, Coordinator, Custodian, CustodyError, Durable, EffectError, EffectRecord, Handle,
    OrderError, ReplicaError, commit_intent, effect, spending, standing,
};
use orbist_policy::{Grant, Lifetime, Operation, Permission};
use orbist_protocol::{PeerIdentity, Timestamp};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub effect: &'a str,
    pub scope: &'a str,
    pub permission: Permission,
    pub now: u64,
    pub verified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Consent {
    #[error("withheld")]
    Withheld,
    #[error("denied")]
    Denied,
    #[error("timeout")]
    Timeout,
    #[error("unavailable")]
    Unavailable,
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("policy denies this operation")]
    Denied,
    #[error("authority could not be verified at invocation")]
    Unverifiable,
    #[error("consent was {0}")]
    Consent(Consent),
    #[error(transparent)]
    Custody(#[from] CustodyError),
    #[error(transparent)]
    Order(#[from] OrderError),
    #[error(transparent)]
    Effect(#[from] EffectError),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

pub fn scope_of(operation: &Operation) -> Result<String, serde_json::Error> {
    serde_json::to_string(operation)
}

fn consent_key(effect: &str) -> String {
    format!("consent/{effect}")
}

fn always_key(scope: &str) -> String {
    format!("always:{scope}")
}

pub fn approve(
    journal: &mut impl Durable,
    effect: &str,
    grant: &Grant,
) -> Result<(), ReplicaError> {
    let scope = scope_of(grant.operation())?;
    let approval = match grant.lifetime() {
        Lifetime::Once => effect.to_owned(),
        Lifetime::Always => always_key(&scope),
    };
    orbist_fleet::approve(journal, &approval, &scope)?;
    journal.record(&[journal::delete(consent_key(effect))])
}

pub fn withhold(
    journal: &mut impl Durable,
    effect: &str,
    outcome: Consent,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(consent_key(effect), &outcome)?])
}

pub fn hold(
    journal: &mut impl Durable,
    task: &str,
    effect: &str,
    outcome: Consent,
) -> Result<(), ReplicaError> {
    journal.record(&[
        journal::delete(queued_key(effect)),
        journal::put(journal::held_key(task), &(task, outcome.to_string()))?,
    ])
}

pub fn held_reason(journal: &impl Durable, task: &str) -> Result<Option<String>, ReplicaError> {
    let held: Option<(String, String)> = journal::read(journal, &journal::held_key(task))?;
    Ok(held.map(|(_, reason)| reason))
}

fn allowed_always(journal: &impl Durable, request: &Request<'_>) -> bool {
    let approval = always_key(request.scope);
    standing(journal, &approval, request.scope, request.now).is_ok()
}

fn admissible(request: &Request<'_>) -> Result<(), Refused> {
    if request.permission == Permission::Deny {
        Err(Refused::Denied)
    } else if request.verified {
        Ok(())
    } else {
        Err(Refused::Unverifiable)
    }
}

fn queued_key(id: &str) -> String {
    format!("queued/{id}")
}

pub fn queue(journal: &mut impl Durable, id: &str) -> Result<(), ReplicaError> {
    if effect(journal, id)?.is_some() {
        return Ok(());
    }
    journal.record(&[journal::put(queued_key(id), &id)?])
}

pub fn queued(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    let mut queued: Vec<String> = journal::scan(journal, "queued/")?;
    let held: Vec<(String, String)> = journal::scan(journal, "held/")?;
    queued.extend(held.into_iter().map(|(subject, _)| subject));
    Ok(queued)
}

pub fn commit(journal: &mut impl Durable, request: &Request<'_>) -> Result<Admission, Refused> {
    admissible(request)?;
    if let Some(outcome) = journal::read(journal, &consent_key(request.effect))? {
        return Err(Refused::Consent(outcome));
    }
    let recorded = effect(journal, request.effect)?;
    let retry = recorded.as_ref().is_some_and(EffectRecord::awaits_retry);
    let mut alongside = Vec::new();
    if request.permission == Permission::Ask && !allowed_always(journal, request) {
        if retry {
            standing(journal, request.effect, request.scope, request.now)?;
        } else {
            alongside.push(spending(
                journal,
                request.effect,
                request.scope,
                request.now,
            )?);
        }
    }
    if recorded.is_none() {
        alongside.push(journal::delete(queued_key(request.effect)));
    }
    Ok(commit_intent(
        journal,
        request.effect,
        request.scope,
        &alongside,
    )?)
}

pub fn redeem<'a>(
    journal: &impl Durable,
    request: &Request<'_>,
    custodian: &'a mut Custodian,
    home: &Coordinator,
    peer: &PeerIdentity,
    task: &str,
    handle: &Handle,
) -> Result<&'a SecretString, Refused> {
    admissible(request)?;
    if request.permission == Permission::Ask && !allowed_always(journal, request) {
        standing(journal, request.effect, request.scope, request.now)?;
    }
    let now = Timestamp(request.now);
    Ok(custodian.redeem(home, peer, handle, task, now)?)
}
