use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{PeerIdentity, QUOTA_READER, Refusal};
use orbist_remote::usage::{TokenCounts, UsageEvent};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub window: u64,
    pub remaining: u64,
    pub limit: Option<u64>,
    pub resets_at: Option<u64>,
    #[serde(default)]
    pub window_ms: Option<u64>,
    #[serde(default)]
    pub percentage: bool,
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
    pub expected: Option<u8>,
    pub pace_per_hour: Option<u64>,
    pub resets_at: Option<u64>,
    pub read_at: Option<u64>,
    pub failed: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Meter {
    limit: Option<u64>,
    resets_at: Option<u64>,
    read_at: u64,
    first_at: u64,
    first_remaining: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    percentage: bool,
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    token_breakdowns: BTreeMap<String, TokenCounts>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    failed: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Stamp {
    pub(crate) at: u64,
    pub(crate) money: Option<u64>,
    #[serde(default)]
    pub(crate) reported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) estimated_money: Option<u64>,
}

impl Stamp {
    pub(crate) fn reported_money(self) -> Option<u64> {
        orbist_trace::skip!("Pure accessor for provider-reported receipt cost");
        self.reported.then_some(self.money).flatten()
    }

    pub(crate) fn estimated_money(self) -> Option<u64> {
        orbist_trace::skip!("Pure accessor for estimated receipt cost");
        if self.reported {
            None
        } else {
            self.estimated_money.or(self.money)
        }
    }
}

const PRICED_TOKENS: u64 = 1_000_000;

pub(super) fn wall_clock() -> u64 {
    orbist_trace::skip!("Samples wall time for receipt and allowance freshness");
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

pub fn apply_reading(
    journal: &mut impl Durable,
    account: &str,
    outcome: Result<Option<Reading>, &str>,
    now: u64,
) -> Result<(), ReplicaError> {
    let mut ledger = ledger(journal, account)?;
    if ledger.meter.is_some_and(|meter| meter.read_at > now) {
        return Ok(());
    }
    let masked = orbist_protocol::account::mask_account(account);
    match outcome {
        Ok(Some(reading)) => {
            if ledger
                .sample
                .is_some_and(|known| known.window > reading.window)
            {
                return Ok(());
            }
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
                window_ms: reading.window_ms,
                percentage: reading.percentage,
            });
            ledger.failed = false;
            accept(
                &mut ledger,
                Sample {
                    window: reading.window,
                    remaining: reading.remaining,
                },
            );
            store(journal, account, &ledger)?;
            orbist_trace::event!(
                "quota.refreshed",
                "account": masked,
                "remaining": ledger.sample.map(|sample| sample.remaining),
            );
            Ok(())
        }
        Ok(None) => {
            if ledger.sample.is_some() && ledger.fresh {
                ledger.fresh = false;
                ledger.failed = true;
                store(journal, account, &ledger)?;
            }
            orbist_trace::event!("quota.unavailable", "account": masked);
            Ok(())
        }
        Err(_) => {
            ledger.fresh = false;
            ledger.failed = true;
            store(journal, account, &ledger)?;
            orbist_trace::event!("quota.refresh_failed", "account": masked);
            Ok(())
        }
    }
}

pub fn take_reading(
    journal: &mut impl Durable,
    reader: &CommandReader,
    account: &str,
    now: u64,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("apply_reading records the quota refresh outcome");
    let outcome = reader
        .read_account(account)
        .map(Some)
        .ok_or("quota reader failed");
    apply_reading(journal, account, outcome, now)
}

pub fn standing(journal: &impl Durable, account: &str, now: u64) -> Result<Standing, ReplicaError> {
    orbist_trace::skip!("Read-only quota standing projection");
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
    let expected = measured.and_then(|(_, meter)| {
        let reset = meter.resets_at?;
        let duration = meter.window_ms.filter(|&ms| ms > 0)?;
        let start = reset.saturating_sub(duration);
        let elapsed = now.saturating_sub(start).min(duration);
        let pct = u128::from(elapsed).saturating_mul(100) / u128::from(duration);
        u8::try_from(pct.min(100)).ok()
    });
    Ok(Standing {
        allowance,
        percent: measured.and_then(|(sample, meter)| {
            let limit = meter.limit.filter(|limit| *limit > 0)?;
            Some(sample.remaining.saturating_mul(100) / limit)
        }),
        expected,
        pace_per_hour: measured.and_then(|(sample, meter)| {
            let elapsed = meter.read_at.checked_sub(meter.first_at)?;
            let used = meter.first_remaining.saturating_sub(sample.remaining);
            used.saturating_mul(HOUR).checked_div(elapsed)
        }),
        resets_at,
        read_at: meter.map(|meter| meter.read_at),
        failed: ledger.failed,
    })
}

pub fn quota_as_of(journal: &impl Durable) -> Result<Option<u64>, ReplicaError> {
    orbist_trace::skip!("Read-only aggregation of the latest quota read timestamp");
    Ok(journal::scan::<Ledger>(journal, "quota/")?
        .into_iter()
        .filter_map(|ledger| ledger.meter.map(|meter| meter.read_at))
        .max())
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
        Some(sample) => {
            ledger.failed = false;
            accept(&mut ledger, sample);
        }
        None => {
            ledger.fresh = false;
            ledger.failed = true;
        }
    }
    store(journal, account, &ledger)?;
    orbist_trace::event!(
        "quota.refreshed",
        "account": orbist_protocol::account::mask_account(account),
        "fresh": ledger.fresh,
    );
    Ok(())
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
    orbist_trace::skip!(
        "Internal quota ledger helper; callers record quota.spend or usage.recorded"
    );
    if ledger.charges.iter().any(|known| known == charge) {
        return false;
    }
    ledger.charges.push(charge.to_owned());
    ledger.costs.push(amount);
    let money = ledger
        .price
        .map(|price| amount.saturating_mul(price) / PRICED_TOKENS);
    ledger.stamps.insert(
        charge.to_owned(),
        Stamp {
            at,
            money,
            reported: false,
            estimated_money: None,
        },
    );
    ledger.unresolved.remove(charge);
    if !ledger.meter.is_some_and(|m| m.percentage)
        && let Some(sample) = &mut ledger.sample
    {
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

pub fn spend_reported_at(
    journal: &mut impl Durable,
    account: &str,
    charge: &str,
    amount: u64,
    usd_micros: u64,
    at: u64,
) -> Result<(), ReplicaError> {
    let mut ledger = ledger(journal, account)?;
    if charge_once(&mut ledger, charge, amount, at) {
        ledger.stamps.insert(
            charge.to_owned(),
            Stamp {
                at,
                money: Some(usd_micros),
                reported: true,
                estimated_money: None,
            },
        );
        store(journal, account, &ledger)?;
        orbist_trace::event!(
            "quota.spend",
            "account": account,
            "charge": charge,
            "tokens": amount,
            "reported_micros": usd_micros,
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

const PICO_PER_MICRO: u64 = 1_000_000;

pub fn record_token_usage(
    journal: &mut impl Durable,
    account: &str,
    id: &str,
    event: &UsageEvent,
    at: u64,
) -> Result<bool, ReplicaError> {
    orbist_trace::event!("usage.recorded", "account": account, "effect": id);
    let confirmed = effect(journal, id)?.is_some_and(|record| record.result.is_some());
    let mut ledger = ledger(journal, account)?;
    if ledger.charges.iter().any(|known| known == id) {
        return Ok(false);
    }
    if let (true, Some(counts)) = (confirmed, event.tokens) {
        let total = counts.total_tokens();
        if !charge_once(&mut ledger, id, total, at) {
            return Ok(false);
        }
        ledger.token_breakdowns.insert(id.to_owned(), counts);
        if let Some(reported_pico) = event.reported_cost_pico {
            ledger.stamps.insert(
                id.to_owned(),
                Stamp {
                    at,
                    money: Some(reported_pico / PICO_PER_MICRO),
                    reported: true,
                    estimated_money: None,
                },
            );
        } else if let Some(estimated_pico) = event.estimated_cost_pico {
            let existing_money = ledger.stamps.get(id).and_then(|stamp| stamp.money);
            ledger.stamps.insert(
                id.to_owned(),
                Stamp {
                    at,
                    money: existing_money,
                    reported: false,
                    estimated_money: Some(estimated_pico / PICO_PER_MICRO),
                },
            );
        }
        store(journal, account, &ledger)?;
        Ok(true)
    } else {
        if ledger.unresolved.insert(id.to_owned()) {
            store(journal, account, &ledger)?;
        }
        Ok(false)
    }
}

pub fn token_breakdown(
    journal: &impl Durable,
    account: &str,
    id: &str,
) -> Result<Option<TokenCounts>, ReplicaError> {
    orbist_trace::skip!("Read-only token breakdown lookup");
    Ok(ledger(journal, account)?.token_breakdowns.get(id).copied())
}

pub fn account_token_totals(
    journal: &impl Durable,
    account: &str,
) -> Result<TokenCounts, ReplicaError> {
    orbist_trace::skip!("Read-only token total aggregation");
    let mut totals = TokenCounts::default();
    for counts in ledger(journal, account)?.token_breakdowns.values() {
        totals.add_assign(counts);
    }
    Ok(totals)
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
    orbist_trace::skip!(
        "Records System 1 usage receipts under the quota ledger; callers trace delivery"
    );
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
                    reported: spend.usd_micros.is_some(),
                    estimated_money: None,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution::effects::{Admission, ExternalService, commit_intent, invoke};
    use orbist_domain::recovery::EffectOutcome;
    use orbist_remote::usage::CodexUsage;
    use orbist_store::Store;

    struct Confirmed;

    impl ExternalService for Confirmed {
        fn invoke(&mut self, _effect: &str, _operation: &str) -> Option<String> {
            Some("ok".to_owned())
        }

        fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
            (EffectOutcome::ConfirmedSuccess, Some("ok".to_owned()))
        }
    }

    #[test]
    fn record_token_usage_splits_cache_prevents_duplicates_and_refuses_estimate_billing()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("orbist.redb");
        {
            let mut journal = Store::open(&path)?;
            reset_allowance(&mut journal, "pro", 10_000)?;
            for effect_id in ["eff-reported", "eff-estimated"] {
                if let Admission::Invoke(committed) =
                    commit_intent(&mut journal, effect_id, "turn", &[])?
                {
                    invoke(&mut journal, &mut Confirmed, committed)?;
                }
            }

            let reported_counts = TokenCounts::from(CodexUsage {
                input_tokens: 1000,
                cached_input_tokens: 400,
                cache_write_input_tokens: 100,
                output_tokens: 200,
                reasoning_output_tokens: 50,
                total_tokens: Some(1200),
            });
            let reported_event = UsageEvent {
                tokens: Some(reported_counts),
                reported_cost_pico: Some(25_000_000),
                estimated_cost_pico: Some(99_000_000),
            };
            assert!(record_token_usage(
                &mut journal,
                "pro",
                "eff-reported",
                &reported_event,
                100
            )?);
            assert!(!record_token_usage(
                &mut journal,
                "pro",
                "eff-reported",
                &reported_event,
                101
            )?);

            let estimated_only = UsageEvent {
                tokens: TokenCounts::claude(100, 300, Some(50), None, None, 50, 0),
                reported_cost_pico: None,
                estimated_cost_pico: Some(40_000_000),
            };
            assert!(record_token_usage(
                &mut journal,
                "pro",
                "eff-estimated",
                &estimated_only,
                200
            )?);

            assert!(!record_token_usage(
                &mut journal,
                "pro",
                "eff-unconfirmed",
                &reported_event,
                300
            )?);
        }

        let reopened = Store::open(&path)?;
        assert_eq!(allowance(&reopened, "pro")?, Allowance::Fresh(8300));
        assert_eq!(unresolved_usage(&reopened, "pro")?, ["eff-unconfirmed"]);
        let saved = ledger(&reopened, "pro")?;
        assert_eq!(
            saved.stamps.get("eff-reported").and_then(|s| s.money),
            Some(25)
        );
        assert_eq!(
            saved
                .stamps
                .get("eff-reported")
                .and_then(|s| s.reported_money()),
            Some(25)
        );
        assert_eq!(
            saved
                .stamps
                .get("eff-reported")
                .and_then(|s| s.estimated_money()),
            None
        );
        assert_eq!(
            saved.stamps.get("eff-estimated").and_then(|s| s.money),
            None
        );
        assert_eq!(
            saved
                .stamps
                .get("eff-estimated")
                .and_then(|s| s.reported_money()),
            None
        );
        assert_eq!(
            saved
                .stamps
                .get("eff-estimated")
                .and_then(|s| s.estimated_money()),
            Some(40)
        );
        let split = token_breakdown(&reopened, "pro", "eff-reported")?.ok_or("missing split")?;
        assert_eq!(split.input_tokens, 500);
        assert_eq!(split.cache_read_tokens, 400);
        assert_eq!(split.cache_write_tokens, 100);
        let totals = account_token_totals(&reopened, "pro")?;
        assert_eq!(totals.input_tokens, 600);
        assert_eq!(totals.cache_read_tokens, 700);
        assert_eq!(totals.cache_write_tokens, 150);
        assert_eq!(totals.total_tokens(), 1700);
        Ok(())
    }

    #[test]
    fn legacy_stamp_deserializes_as_estimated_without_reported_flag()
    -> Result<(), Box<dyn std::error::Error>> {
        let legacy: Stamp = serde_json::from_str(r#"{"at":100,"money":2000000}"#)?;
        assert_eq!(legacy.at, 100);
        assert_eq!(legacy.money, Some(2_000_000));
        assert!(!legacy.reported);
        assert_eq!(legacy.reported_money(), None);
        assert_eq!(legacy.estimated_money(), Some(2_000_000));

        let unpriced: Stamp = serde_json::from_str(r#"{"at":200,"money":null}"#)?;
        assert_eq!(unpriced.reported_money(), None);
        assert_eq!(unpriced.estimated_money(), None);
        Ok(())
    }
}
