use orbist_store::{Change, Scope};
use serde::{Deserialize, Serialize};

use crate::{
    Durable, ReplicaError,
    durable::{find, put},
};

#[derive(Debug, thiserror::Error)]
pub enum OrderError {
    #[error("no such approval")]
    Unknown,
    #[error("the approval was revoked")]
    Revoked,
    #[error("the approval was already used")]
    Spent,
    #[error("the approval expired")]
    Expired,
    #[error("the operation is outside the approved scope")]
    OutOfScope,
    #[error(transparent)]
    Durability(#[from] ReplicaError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub scope: String,
    pub spent: bool,
    pub revoked: bool,
    #[serde(default)]
    pub expires_at: Option<u64>,
}

pub fn accept_request(
    log: &mut impl Durable,
    request: &str,
    text: &str,
) -> Result<(), ReplicaError> {
    log.record(&[put(Scope::Requests, request, &text, 0)?])
}

pub fn request(log: &impl Durable, request: &str) -> Result<Option<String>, ReplicaError> {
    find(log, Scope::Requests, request)
}

pub fn requests(log: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    log.records(Scope::Requests)?
        .into_iter()
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .collect()
}

pub fn approvals(log: &impl Durable) -> Result<Vec<(String, Approval)>, ReplicaError> {
    log.records(Scope::Approvals)?
        .into_iter()
        .map(|record| Ok((record.key, serde_json::from_value(record.value)?)))
        .collect()
}

pub fn approve(log: &mut impl Durable, approval: &str, scope: &str) -> Result<(), ReplicaError> {
    let record = Approval {
        scope: scope.to_owned(),
        spent: false,
        revoked: false,
        expires_at: None,
    };
    save(log, approval, &record)
}

/// Reserve a single launch for the admitted digest. A duplicate must never
/// renew a spent, expired or revoked grant.
pub fn reserve_launch(
    log: &mut impl Durable,
    approval: &str,
    digest: &str,
    now_ms: u64,
) -> Result<(), OrderError> {
    match standing(log, approval, digest, now_ms) {
        Err(OrderError::Unknown) => {
            let window = crate::coordinator::HEARTBEAT_TIMEOUT.as_secs() * 1000;
            save(
                log,
                approval,
                &Approval {
                    scope: digest.to_owned(),
                    spent: false,
                    revoked: false,
                    expires_at: Some(now_ms.saturating_add(window)),
                },
            )?;
            Ok(())
        }
        other => other.map(drop),
    }
}

pub fn revoke(log: &mut impl Durable, approval: &str) -> Result<(), OrderError> {
    let mut record = load(log, approval)?;
    record.revoked = true;
    Ok(save(log, approval, &record)?)
}

pub fn expire(log: &mut impl Durable, approval: &str, at: u64) -> Result<(), OrderError> {
    let mut record = load(log, approval)?;
    record.expires_at = Some(at);
    Ok(save(log, approval, &record)?)
}

pub fn standing(
    log: &impl Durable,
    approval: &str,
    operation: &str,
    now: u64,
) -> Result<Approval, OrderError> {
    let record = load(log, approval)?;
    if record.revoked {
        Err(OrderError::Revoked)
    } else if record.expires_at.is_some_and(|at| at <= now) {
        Err(OrderError::Expired)
    } else if record.scope != operation {
        Err(OrderError::OutOfScope)
    } else {
        Ok(record)
    }
}

pub fn spending(
    log: &impl Durable,
    approval: &str,
    operation: &str,
    now: u64,
) -> Result<Change, OrderError> {
    let mut record = standing(log, approval, operation, now)?;
    if record.spent {
        return Err(OrderError::Spent);
    }
    record.spent = true;
    Ok(put(Scope::Approvals, approval, &record, 0)?)
}

pub fn spend(log: &mut impl Durable, approval: &str, operation: &str) -> Result<(), OrderError> {
    let change = spending(log, approval, operation, 0)?;
    Ok(log.record(&[change])?)
}

fn load(log: &impl Durable, approval: &str) -> Result<Approval, OrderError> {
    find(log, Scope::Approvals, approval)?.ok_or(OrderError::Unknown)
}

fn save(log: &mut impl Durable, approval: &str, record: &Approval) -> Result<(), ReplicaError> {
    log.record(&[put(Scope::Approvals, approval, record, 0)?])
}
