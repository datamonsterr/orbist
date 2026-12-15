use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use super::{AgentError, agent_launches, disown_login, record_login};
use crate::journal;

const BOUND_ORIGINS: [&str; 3] = ["system", "OS-keychain-only", "enterprise-bound"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub account: String,
    pub holder: String,
    pub epoch: u64,
    pub bound: bool,
    pub refreshing: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum LeaseError {
    #[error("no lease")]
    Unknown,
    #[error("stale epoch")]
    Stale,
    #[error("busy")]
    Busy,
    #[error("device bound")]
    Bound,
    #[error("device revoked")]
    Revoked,
    #[error(transparent)]
    Login(#[from] AgentError),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn key(account: &str) -> String {
    format!("lease/{account}")
}

fn barred_key(device: &str) -> String {
    format!("barred/{device}")
}

pub fn bar_device(journal: &mut impl Durable, device: &str) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(barred_key(device), &true)?])
}

fn barred(journal: &impl Durable, device: &str) -> Result<bool, ReplicaError> {
    Ok(journal::read(journal, &barred_key(device))?.unwrap_or_default())
}

pub fn lease(journal: &impl Durable, account: &str) -> Result<Option<Lease>, ReplicaError> {
    journal::read(journal, &key(account))
}

fn held(journal: &impl Durable, account: &str) -> Result<Lease, LeaseError> {
    if account.trim().is_empty() {
        return Err(LeaseError::Unknown);
    }
    lease(journal, account)?
        .filter(|lease| lease.account == account)
        .ok_or(LeaseError::Unknown)
}

pub fn store_lease(journal: &mut impl Durable, lease: &Lease) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(key(&lease.account), lease)?])
}

pub fn import_login(
    journal: &mut impl Durable,
    account: &str,
    provider: &str,
    device: &str,
    origin: &str,
) -> Result<Lease, LeaseError> {
    if account.trim().is_empty() || device.trim().is_empty() {
        return Err(LeaseError::Unknown);
    }
    if barred(journal, device)? {
        return Err(LeaseError::Revoked);
    }
    if let Some(known) = lease(journal, account)? {
        return Ok(known);
    }
    record_login(journal, account, provider)?;
    if origin == "other user" {
        disown_login(journal, account)?;
    }
    let lease = Lease {
        account: account.to_owned(),
        holder: device.to_owned(),
        epoch: 1,
        bound: BOUND_ORIGINS.contains(&origin),
        refreshing: false,
    };
    store_lease(journal, &lease)?;
    Ok(lease)
}

fn busy(journal: &impl Durable, lease: &Lease) -> Result<bool, ReplicaError> {
    Ok(lease.refreshing
        || agent_launches(journal)?
            .iter()
            .any(|launch| launch.account == lease.account))
}

pub fn transfer_lease(
    journal: &mut impl Durable,
    account: &str,
    target: &str,
    epoch: u64,
) -> Result<Lease, LeaseError> {
    let lease = held(journal, account)?;
    if lease.bound {
        return Err(LeaseError::Bound);
    }
    if barred(journal, target)? || barred(journal, &lease.holder)? {
        return Err(LeaseError::Revoked);
    }
    if lease.epoch != epoch
        || lease.holder.trim().is_empty()
        || target.trim().is_empty()
        || target == lease.holder
    {
        return Err(LeaseError::Stale);
    }
    if busy(journal, &lease)? {
        return Err(LeaseError::Busy);
    }
    let moved = Lease {
        holder: target.to_owned(),
        epoch: epoch.checked_add(1).ok_or(LeaseError::Stale)?,
        ..lease
    };
    store_lease(journal, &moved)?;
    Ok(moved)
}

pub fn authorize_epoch(
    journal: &impl Durable,
    account: &str,
    device: &str,
    epoch: u64,
) -> Result<Lease, LeaseError> {
    let lease = held(journal, account)?;
    if barred(journal, device)? {
        return Err(LeaseError::Revoked);
    }
    if device.trim().is_empty() || lease.holder != device || lease.epoch != epoch {
        return Err(LeaseError::Stale);
    }
    Ok(lease)
}

#[derive(Debug)]
pub struct RefreshAttempt {
    lease: Lease,
    sequence: u64,
}

fn refresh_key(account: &str) -> String {
    format!("refresh-sequence/{account}")
}

pub fn begin_refresh(
    journal: &mut impl Durable,
    account: &str,
    device: &str,
    epoch: u64,
) -> Result<RefreshAttempt, LeaseError> {
    let mut lease = authorize_epoch(journal, account, device, epoch)?;
    if lease.refreshing {
        return Err(LeaseError::Busy);
    }
    let counter = refresh_key(account);
    let sequence = journal::read::<u64>(journal, &counter)?
        .unwrap_or_default()
        .checked_add(1)
        .ok_or(LeaseError::Stale)?;
    lease.refreshing = true;
    journal.record(&[
        journal::put(key(account), &lease)?,
        journal::put(counter, &sequence)?,
    ])?;
    Ok(RefreshAttempt { lease, sequence })
}

pub fn finish_refresh(
    journal: &mut impl Durable,
    attempt: &RefreshAttempt,
) -> Result<(), LeaseError> {
    let expected = &attempt.lease;
    let mut actual = authorize_epoch(journal, &expected.account, &expected.holder, expected.epoch)?;
    if actual != *expected
        || journal::read::<u64>(journal, &refresh_key(&expected.account))? != Some(attempt.sequence)
    {
        return Err(LeaseError::Stale);
    }
    actual.refreshing = false;
    Ok(store_lease(journal, &actual)?)
}
