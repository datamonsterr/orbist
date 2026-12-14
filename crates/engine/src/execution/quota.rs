use std::collections::BTreeSet;

use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{PeerIdentity, QUOTA_READER, Refusal};
use serde::{Deserialize, Serialize};

use super::effects::effect;
use crate::journal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    pub window: u64,
    pub remaining: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allowance {
    Unknown,
    Stale(u64),
    Fresh(u64),
}

pub trait QuotaReader {
    fn read(&self, account: &str) -> Option<Sample>;
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Ledger {
    sample: Option<Sample>,
    fresh: bool,
    charges: Vec<String>,
    #[serde(default)]
    unresolved: BTreeSet<String>,
    #[serde(default)]
    costs: Vec<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum QuotaError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn ledger_key(account: &str) -> String {
    format!("quota/{account}")
}

fn ledger(journal: &impl Durable, account: &str) -> Result<Ledger, ReplicaError> {
    let key = ledger_key(account);
    let found = journal::entries_in::<Ledger>(journal, &key)?
        .into_iter()
        .find(|(name, _)| *name == key);
    Ok(found.map_or_else(Ledger::default, |(_, ledger)| ledger))
}

fn store(journal: &mut impl Durable, account: &str, ledger: &Ledger) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(ledger_key(account), ledger)?])
}

fn accept(ledger: &mut Ledger, sample: Sample) {
    let next = match ledger.sample {
        Some(known) if sample.window < known.window => return,
        Some(known) if sample.window == known.window => Sample {
            remaining: known.remaining.min(sample.remaining),
            ..known
        },
        _ => sample,
    };
    ledger.sample = Some(next);
    ledger.fresh = true;
}

pub fn allowance(journal: &impl Durable, account: &str) -> Result<Allowance, ReplicaError> {
    let ledger = ledger(journal, account)?;
    Ok(match ledger.sample {
        None => Allowance::Unknown,
        Some(sample) if ledger.fresh => Allowance::Fresh(sample.remaining),
        Some(sample) => Allowance::Stale(sample.remaining),
    })
}

pub fn charges(journal: &impl Durable, account: &str) -> Result<Vec<String>, ReplicaError> {
    Ok(ledger(journal, account)?.charges)
}

pub fn refresh_quota(
    journal: &mut impl Durable,
    reader: &impl QuotaReader,
    account: &str,
) -> Result<(), ReplicaError> {
    let mut ledger = ledger(journal, account)?;
    match reader.read(account) {
        Some(sample) => accept(&mut ledger, sample),
        None => ledger.fresh = false,
    }
    store(journal, account, &ledger)
}

pub fn report_quota(
    journal: &mut impl Durable,
    home: &Coordinator,
    peer: &PeerIdentity,
    account: &str,
    sample: Sample,
) -> Result<(), QuotaError> {
    if peer != home.identity() {
        home.confirms(peer)?;
        if !home.capabilities(&peer.node_key).contains(QUOTA_READER) {
            return Err(Refusal::OutOfScope.into());
        }
    }
    let mut ledger = ledger(journal, account)?;
    accept(&mut ledger, sample);
    Ok(store(journal, account, &ledger)?)
}

fn charge_once(ledger: &mut Ledger, charge: &str, amount: u64) -> bool {
    if ledger.charges.iter().any(|known| known == charge) {
        return false;
    }
    ledger.charges.push(charge.to_owned());
    ledger.costs.push(amount);
    ledger.unresolved.remove(charge);
    if let Some(sample) = &mut ledger.sample {
        sample.remaining = sample.remaining.saturating_sub(amount);
    }
    true
}

pub fn spend(
    journal: &mut impl Durable,
    account: &str,
    charge: &str,
    amount: u64,
) -> Result<(), ReplicaError> {
    let mut ledger = ledger(journal, account)?;
    if charge_once(&mut ledger, charge, amount) {
        store(journal, account, &ledger)?;
    }
    Ok(())
}

pub fn record_usage(
    journal: &mut impl Durable,
    account: &str,
    id: &str,
    cost: Option<u64>,
) -> Result<(), ReplicaError> {
    let confirmed = effect(journal, id)?.is_some_and(|record| record.result.is_some());
    let mut ledger = ledger(journal, account)?;
    let changed = match cost {
        Some(cost) if confirmed => charge_once(&mut ledger, id, cost),
        _ if ledger.charges.iter().any(|known| known == id) => false,
        _ => ledger.unresolved.insert(id.to_owned()),
    };
    if changed {
        store(journal, account, &ledger)?;
    }
    Ok(())
}

pub fn unresolved_usage(
    journal: &impl Durable,
    account: &str,
) -> Result<Vec<String>, ReplicaError> {
    Ok(ledger(journal, account)?.unresolved.into_iter().collect())
}

pub(crate) fn costs(journal: &impl Durable, account: &str) -> Result<Vec<u64>, ReplicaError> {
    Ok(ledger(journal, account)?.costs)
}
