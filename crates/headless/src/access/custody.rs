use anyhow::{Result, bail, ensure};
use orbist_engine::execution::{
    Lease, LeaseError, authorize_epoch, bar_device, lease, store_lease, transfer_lease,
};
use orbist_fleet::{Durable, ReplicaError};
use orbist_store::{Change, Record, Scope};

use crate::staged::Staged;

pub(super) struct Journal<'a>(&'a mut dyn Durable);

impl Durable for Journal<'_> {
    fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only custody journal lookup");
        self.0.lookup(scope, key)
    }

    fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        self.0.records(scope)
    }

    fn records_with_prefix(&self, scope: Scope, prefix: &str) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only custody journal prefix scan");
        self.0.records_with_prefix(scope, prefix)
    }

    fn record(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        self.0.record(changes)
    }

    fn authority(&self) -> Option<u64> {
        self.0.authority()
    }
}

pub(super) fn atomic<T>(
    db: &mut impl Durable,
    apply: impl FnOnce(&mut Staged<Journal<'_>>) -> Result<T>,
) -> Result<T> {
    ensure!(db.authority().is_some(), "no current authority");
    let mut tx = Staged::new(Journal(db));
    let batch = tx.batch();
    batch.begin();
    let result = apply(&mut tx)?;
    db.record(&batch.take())?;
    Ok(result)
}

pub fn current(db: &impl Durable, held: &Lease) -> Result<()> {
    ensure!(db.authority().is_some(), "no current authority");
    let actual = authorize_epoch(db, &held.account, &held.holder, held.epoch)?;
    ensure!(!actual.refreshing && actual == *held, "custody unavailable");
    Ok(())
}

fn eligible(db: &impl Durable, held: &Lease, recipient: &str) -> Result<()> {
    ensure!(!recipient.trim().is_empty(), "missing recipient");
    match authorize_epoch(db, &held.account, recipient, held.epoch) {
        Ok(_) | Err(LeaseError::Stale) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Placement<'a> {
    DelegateUntil(u64),
    AtHolder(&'a str),
}

pub struct Delegation<'a> {
    held: Lease,
    recipient: &'a str,
    scope: &'a str,
    issued: u64,
    until: u64,
    local: bool,
}

impl<'a> Delegation<'a> {
    pub fn issue(
        db: &impl Durable,
        held: &Lease,
        recipient: &'a str,
        scope: &'a str,
        now: u64,
        approved_until: u64,
        provider_until: u64,
    ) -> Result<Self> {
        current(db, held)?;
        eligible(db, held, recipient)?;
        let local = provider_until == 0 || held.bound;
        let until = if local {
            approved_until
        } else {
            approved_until.min(provider_until)
        };
        ensure!(!scope.trim().is_empty() && now < until, "invalid grant");
        Ok(Self {
            held: held.clone(),
            recipient,
            scope,
            issued: now,
            until,
            local,
        })
    }

    pub fn authorize(
        &self,
        db: &impl Durable,
        recipient: &str,
        scope: &str,
        now: u64,
    ) -> Result<Placement<'_>> {
        ensure!(
            recipient == self.recipient
                && scope == self.scope
                && (self.issued..self.until).contains(&now),
            "grant mismatch or expired"
        );
        current(db, &self.held)?;
        eligible(db, &self.held, recipient)?;
        Ok(if self.local {
            Placement::AtHolder(&self.held.holder)
        } else {
            Placement::DelegateUntil(self.until)
        })
    }
}

pub enum Outcome {
    Exclusive,
    Unsupported,
    Unknown,
}

fn key(account: &str) -> String {
    format!("custody-pending/{account}")
}

fn hold(db: &mut impl Durable, held: &Lease, target: &str, epoch: u64) -> Result<()> {
    store_lease(
        db,
        &Lease {
            holder: String::new(),
            epoch,
            refreshing: true,
            ..held.clone()
        },
    )?;
    db.record(&[Change::Put(Record {
        scope: Scope::Engine,
        key: key(&held.account),
        updated_at: 0,
        value: serde_json::json!([held.holder, target]),
    })])?;
    Ok(())
}

pub fn transfer(
    db: &mut impl Durable,
    held: &Lease,
    target: &str,
    handoff: impl FnOnce() -> Outcome,
) -> Result<Lease> {
    current(db, held)?;
    let epoch = atomic(db, |tx| {
        let next = transfer_lease(tx, &held.account, target, held.epoch)?;
        hold(tx, held, target, next.epoch)?;
        Ok(next.epoch)
    })?;
    let owner = match handoff() {
        Outcome::Exclusive => target,
        Outcome::Unsupported => &held.holder,
        Outcome::Unknown => bail!("verify exclusive custody before resuming"),
    };
    reconcile(db, &held.account, epoch, owner)
}

pub fn reconcile(
    db: &mut impl Durable,
    account: &str,
    epoch: u64,
    exclusive_holder: &str,
) -> Result<Lease> {
    let mut pending = lease(db, account)?.ok_or(LeaseError::Unknown)?;
    let key = key(account);
    let record = db
        .records(Scope::Engine)?
        .into_iter()
        .find(|r| r.key == key)
        .ok_or(LeaseError::Stale)?;
    let choices: [String; 2] = serde_json::from_value(record.value)?;
    ensure!(
        pending.epoch == epoch
            && pending.refreshing
            && pending.holder.is_empty()
            && choices.iter().any(|s| s == exclusive_holder),
        "unverified holder"
    );
    eligible(db, &pending, exclusive_holder)?;
    exclusive_holder.clone_into(&mut pending.holder);
    pending.refreshing = false;
    atomic(db, |tx| {
        store_lease(tx, &pending)?;
        tx.record(&[Change::Delete {
            scope: Scope::Engine,
            key,
        }])?;
        Ok(pending)
    })
}

pub fn revoke(db: &mut impl Durable, held: &Lease, device: &str) -> Result<()> {
    let actual = authorize_epoch(db, &held.account, &held.holder, held.epoch)?;
    ensure!(
        !device.trim().is_empty() && !actual.holder.is_empty(),
        "invalid revocation"
    );
    let epoch = actual.epoch.checked_add(1).ok_or(LeaseError::Stale)?;
    atomic(db, |tx| {
        bar_device(tx, device)?;
        hold(tx, &actual, &actual.holder, epoch)
    })
}
