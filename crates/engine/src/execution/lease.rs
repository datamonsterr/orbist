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
    lease(journal, account)?.ok_or(LeaseError::Unknown)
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub origin: Lease,
    pub target: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustodyState {
    ExclusiveOrigin,
    ExclusiveTarget,
    Unknown,
}

fn pending_key(account: &str) -> String {
    format!("pending-lease/{account}")
}

pub fn pending_transfer(
    journal: &impl Durable,
    account: &str,
) -> Result<Option<Transfer>, ReplicaError> {
    journal::read(journal, &pending_key(account))
}

pub fn transfer_lease(
    journal: &mut impl Durable,
    account: &str,
    target: &str,
    epoch: u64,
) -> Result<Lease, LeaseError> {
    let pending = stage_transfer(journal, account, target, epoch)?;
    reconcile_transfer(journal, &pending, CustodyState::ExclusiveTarget)
}

pub fn stage_transfer(
    journal: &mut impl Durable,
    account: &str,
    target: &str,
    epoch: u64,
) -> Result<Transfer, LeaseError> {
    let lease = held(journal, account)?;
    if lease.bound {
        return Err(LeaseError::Bound);
    }
    if barred(journal, target)? || barred(journal, &lease.holder)? {
        return Err(LeaseError::Revoked);
    }
    if lease.epoch != epoch || epoch == u64::MAX || target.is_empty() || lease.holder == target {
        return Err(LeaseError::Stale);
    }
    if busy(journal, &lease)? || pending_transfer(journal, account)?.is_some() {
        return Err(LeaseError::Busy);
    }
    let transfer = Transfer {
        origin: lease,
        target: target.to_owned(),
    };
    journal.record(&[journal::put(pending_key(account), &transfer)?])?;
    Ok(transfer)
}

pub fn reconcile_transfer(
    journal: &mut impl Durable,
    transfer: &Transfer,
    state: CustodyState,
) -> Result<Lease, LeaseError> {
    let account = &transfer.origin.account;
    if pending_transfer(journal, account)?.as_ref() != Some(transfer)
        || held(journal, account)? != transfer.origin
    {
        return Err(LeaseError::Stale);
    }
    let holder = match state {
        CustodyState::Unknown => return Err(LeaseError::Busy),
        CustodyState::ExclusiveOrigin => &transfer.origin.holder,
        CustodyState::ExclusiveTarget => &transfer.target,
    };
    if barred(journal, holder)? {
        return Err(LeaseError::Revoked);
    }
    let moved = Lease {
        holder: holder.clone(),
        epoch: transfer
            .origin
            .epoch
            .checked_add(1)
            .ok_or(LeaseError::Stale)?,
        ..transfer.origin.clone()
    };
    journal.record(&[
        journal::put(key(account), &moved)?,
        journal::delete(pending_key(account)),
    ])?;
    Ok(moved)
}

pub fn authorize_epoch(
    journal: &impl Durable,
    account: &str,
    device: &str,
    epoch: u64,
) -> Result<Lease, LeaseError> {
    let lease = held(journal, account)?;
    if pending_transfer(journal, account)?.is_some() {
        return Err(LeaseError::Busy);
    }
    if barred(journal, device)? {
        return Err(LeaseError::Revoked);
    }
    if lease.holder != device || lease.epoch != epoch {
        return Err(LeaseError::Stale);
    }
    Ok(lease)
}

pub fn begin_refresh(
    journal: &mut impl Durable,
    account: &str,
    device: &str,
    epoch: u64,
) -> Result<(), LeaseError> {
    let lease = authorize_epoch(journal, account, device, epoch)?;
    if lease.refreshing {
        return Err(LeaseError::Busy);
    }
    let lease = Lease {
        refreshing: true,
        ..lease
    };
    Ok(store_lease(journal, &lease)?)
}

pub fn finish_refresh(journal: &mut impl Durable, account: &str) -> Result<(), LeaseError> {
    let lease = Lease {
        refreshing: false,
        ..held(journal, account)?
    };
    Ok(store_lease(journal, &lease)?)
}
