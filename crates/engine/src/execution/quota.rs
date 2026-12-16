use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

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

const STALE_AFTER: u64 = 900_000;
const HOUR: u64 = 3_600_000;

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Reading {
    pub window: u64,
    pub remaining: u64,
    pub limit: Option<u64>,
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandReader {
    pub program: String,
    pub arguments: Vec<String>,
}

impl CommandReader {
    fn read_account(&self, account: &str) -> Option<Reading> {
        let output = Command::new(&self.program)
            .args(&self.arguments)
            .arg(account)
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| serde_json::from_slice(&output.stdout).ok())
            .flatten()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    pub allowance: Allowance,
    pub percent: Option<u64>,
    pub pace_per_hour: Option<u64>,
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Meter {
    limit: Option<u64>,
    resets_at: Option<u64>,
    read_at: u64,
    first_at: u64,
    first_remaining: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Ledger {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    system1: BTreeMap<String, serde_json::Value>,
    sample: Option<Sample>,
    fresh: bool,
    charges: Vec<String>,
    #[serde(default)]
    unresolved: BTreeSet<String>,
    #[serde(default)]
    costs: Vec<u64>,
    #[serde(default)]
    meter: Option<Meter>,
    #[serde(default)]
    price: Option<u64>,
    #[serde(default)]
    stamps: BTreeMap<String, Stamp>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Stamp {
    pub(crate) at: u64,
    pub(crate) money: Option<u64>,
}

const PRICED_TOKENS: u64 = 1_000_000;

fn wall_clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .unwrap_or_default()
}

pub fn set_price(
    journal: &mut impl Durable,
    account: &str,
    micros_per_million_tokens: u64,
) -> Result<(), ReplicaError> {
    let mut ledger = ledger(journal, account)?;
    ledger.price = Some(micros_per_million_tokens);
    store(journal, account, &ledger)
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

pub fn reset_allowance(
    journal: &mut impl Durable,
    account: &str,
    remaining: u64,
) -> Result<(), ReplicaError> {
    let mut ledger = ledger(journal, account)?;
    let window = ledger
        .sample
        .map_or(1, |sample| sample.window.saturating_add(1));
    accept(&mut ledger, Sample { window, remaining });
    store(journal, account, &ledger)
}

pub fn mark_stale(journal: &mut impl Durable, account: &str) -> Result<(), ReplicaError> {
    let mut ledger = ledger(journal, account)?;
    ledger.fresh = false;
    store(journal, account, &ledger)
}

pub fn take_reading(
    journal: &mut impl Durable,
    reader: &CommandReader,
    account: &str,
    now: u64,
) -> Result<(), ReplicaError> {
    let mut ledger = ledger(journal, account)?;
    let Some(reading) = reader.read_account(account) else {
        ledger.fresh = false;
        return store(journal, account, &ledger);
    };
    let same_window = ledger
        .sample
        .is_some_and(|known| known.window == reading.window);
    let (first_at, first_remaining) = ledger
        .meter
        .filter(|_| same_window)
        .map_or((now, reading.remaining), |meter| {
            (meter.first_at, meter.first_remaining)
        });
    ledger.meter = Some(Meter {
        limit: reading.limit,
        resets_at: reading.resets_at,
        read_at: now,
        first_at,
        first_remaining,
    });
    accept(
        &mut ledger,
        Sample {
            window: reading.window,
            remaining: reading.remaining,
        },
    );
    store(journal, account, &ledger)
}

pub fn standing(journal: &impl Durable, account: &str, now: u64) -> Result<Standing, ReplicaError> {
    let ledger = ledger(journal, account)?;
    let meter = ledger.meter;
    let resets_at = meter.and_then(|meter| meter.resets_at);
    let sample = ledger
        .sample
        .filter(|_| resets_at.is_none_or(|reset| now < reset));
    let current = meter.is_none_or(|meter| now.saturating_sub(meter.read_at) <= STALE_AFTER);
    let allowance = match sample {
        None => Allowance::Unknown,
        Some(sample) if ledger.fresh && current => Allowance::Fresh(sample.remaining),
        Some(sample) => Allowance::Stale(sample.remaining),
    };
    let measured = sample.zip(meter);
    Ok(Standing {
        allowance,
        percent: measured.and_then(|(sample, meter)| {
            let limit = meter.limit.filter(|limit| *limit > 0)?;
            Some(sample.remaining.saturating_mul(100) / limit)
        }),
        pace_per_hour: measured.and_then(|(sample, meter)| {
            let elapsed = meter.read_at.checked_sub(meter.first_at)?;
            let used = meter.first_remaining.saturating_sub(sample.remaining);
            used.saturating_mul(HOUR).checked_div(elapsed)
        }),
        resets_at,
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

fn charge_once(ledger: &mut Ledger, charge: &str, amount: u64, at: u64) -> bool {
    if ledger.charges.iter().any(|known| known == charge) {
        return false;
    }
    ledger.charges.push(charge.to_owned());
    ledger.costs.push(amount);
    let money = ledger
        .price
        .map(|price| amount.saturating_mul(price) / PRICED_TOKENS);
    ledger.stamps.insert(charge.to_owned(), Stamp { at, money });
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
    spend_at(journal, account, charge, amount, wall_clock())
}

pub fn admit_shared_run(
    journal: &mut impl Durable,
    account: &str,
    workspace: &str,
    run: &str,
    at: u64,
) -> Result<bool, ReplicaError> {
    if journal.authority().is_none()
        || [account, workspace, run]
            .iter()
            .any(|s| s.trim().is_empty())
    {
        return Ok(false);
    }
    if !matches!(
        standing(journal, account, at)?.allowance,
        Allowance::Fresh(1..)
    ) {
        return Ok(false);
    }
    let mut ledger = ledger(journal, account)?;
    let charge = serde_json::to_string(&("shared", workspace, run))?;
    if !charge_once(&mut ledger, &charge, 1, at) {
        return Ok(false);
    }
    store(journal, account, &ledger)?;
    Ok(true)
}

pub fn spend_at(
    journal: &mut impl Durable,
    account: &str,
    charge: &str,
    amount: u64,
    at: u64,
) -> Result<(), ReplicaError> {
    let mut ledger = ledger(journal, account)?;
    if charge_once(&mut ledger, charge, amount, at) {
        store(journal, account, &ledger)?;
        orbist_trace::event!(
            "quota.spend",
            "account": account,
            "charge": charge,
            "tokens": amount,
            "remaining": ledger.sample.as_ref().map(|sample| sample.remaining),
        );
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
        Some(cost) if confirmed => charge_once(&mut ledger, id, cost, wall_clock()),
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

use super::usage::{Entry, Operation, System1Receipt};

pub(super) fn receipts(journal: &impl Durable) -> Result<Vec<Entry>, ReplicaError> {
    let mut entries = vec![];
    for ledger in journal::scan::<Ledger>(journal, "quota/")? {
        for value in ledger.system1.into_values().filter(|v| v["version"] == 1) {
            entries.push(serde_json::from_value(value)?);
        }
    }
    Ok(entries)
}

pub fn record_system1(
    journal: &mut impl Durable,
    op: &Operation,
    receipt: &System1Receipt,
) -> Result<bool, ReplicaError> {
    let valid =
        |s: &str| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
    let identity = [
        &op.machine,
        &op.account,
        &op.project,
        &op.session,
        &op.operation,
    ];
    if !identity.iter().all(|s| valid(s)) {
        return Ok(false);
    }
    let attempt = match receipt {
        System1Receipt::Delivery {
            features,
            estimator,
            savings,
        } => {
            if estimator != "utf8-v1"
                || features.is_empty()
                || features.len() > 16
                || !features.iter().all(|s| valid(s))
                || savings.saved != savings.before.saturating_sub(savings.after)
            {
                return Ok(false);
            }
            None
        }
        System1Receipt::Attempt {
            id,
            turn,
            provider,
            model,
            ..
        } => {
            if !valid(id)
                || !valid(model)
                || !valid(provider)
                || turn.as_ref().is_some_and(|v| !valid(v))
            {
                return Ok(false);
            }
            Some(id)
        }
    };
    let key = serde_json::to_string(&(identity, attempt))?;
    let mut ledger = ledger(journal, &op.account)?;
    if ledger.system1.contains_key(&key) {
        return Ok(false);
    }
    if let System1Receipt::Attempt { turn, spend, .. } = receipt {
        let mut charge = key.as_str();
        if let Some(turn) = turn {
            let mut shared = false;
            for entry in ledger
                .system1
                .values()
                .filter(|v| v["receipt"]["attempt"]["turn"] == *turn)
            {
                let origin = &entry["operation"];
                if origin["machine"] == op.machine
                    && origin["project"] == op.project
                    && origin["session"] == op.session
                {
                    return Ok(false);
                }
                shared = true;
            }
            if !shared {
                charge = turn;
            }
        }
        if let Some(amount) = spend.input.and_then(|i| i.checked_add(spend.output?)) {
            charge_once(&mut ledger, charge, amount, op.timestamp);
            ledger.stamps.insert(
                charge.to_owned(),
                Stamp {
                    at: op.timestamp,
                    money: spend.usd_micros,
                },
            );
        } else if !ledger.charges.iter().any(|s| s == charge) {
            ledger.unresolved.insert(charge.to_owned());
        }
    }
    ledger.system1.insert(
        key,
        serde_json::to_value(Entry {
            version: 1,
            operation: op.clone(),
            receipt: receipt.clone(),
        })?,
    );
    store(journal, &op.account, &ledger)?;
    Ok(true)
}
