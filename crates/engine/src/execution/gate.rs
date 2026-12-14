use orbist_fleet::{
    Admission, Coordinator, Custodian, CustodyError, Durable, EffectError, EffectRecord, Handle,
    OrderError, ReplicaError, commit_intent, effect, spending, standing,
};
use orbist_policy::{Operation, Permission};
use orbist_protocol::{PeerIdentity, Timestamp};
use orbist_store::Scope;
use secrecy::SecretString;

use crate::journal;

#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub effect: &'a str,
    pub scope: &'a str,
    pub permission: Permission,
    pub now: u64,
    pub verified: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("policy denies this operation")]
    Denied,
    #[error("authority could not be verified at invocation")]
    Unverifiable,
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

pub fn approve(journal: &mut impl Durable, effect: &str, scope: &str) -> Result<(), ReplicaError> {
    orbist_fleet::approve(journal, effect, scope)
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
    journal
        .records(Scope::Engine)?
        .into_iter()
        .filter(|record| record.key.starts_with("queued/"))
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .collect()
}

pub fn commit(journal: &mut impl Durable, request: &Request<'_>) -> Result<Admission, Refused> {
    admissible(request)?;
    let recorded = effect(journal, request.effect)?;
    let retry = recorded.as_ref().is_some_and(EffectRecord::awaits_retry);
    let mut alongside = Vec::new();
    if request.permission == Permission::Ask {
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
    capabilities: &[String],
    handle: &Handle,
) -> Result<&'a SecretString, Refused> {
    admissible(request)?;
    if request.permission == Permission::Ask {
        standing(journal, request.effect, request.scope, request.now)?;
    }
    let now = Timestamp(request.now);
    Ok(custodian.redeem(home, peer, capabilities, handle, now)?)
}
