use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::{
    disclosure::{Channel, Outbound, Report, Settings, deliver, prepare},
    scrub::Scrubber,
};

#[derive(Debug, Clone)]
pub struct Usage {
    pub provider: String,
    pub account: String,
    pub tokens: u64,
    pub time: u64,
}

#[derive(Debug, Default)]
pub struct Reporter {
    queue: Vec<Report>,
    totals: BTreeMap<String, u64>,
}

impl Reporter {
    pub fn record(&mut self, usage: &Usage, scrubber: &Scrubber, settings: &Settings) {
        let account = scrubber.text(&usage.account).value().clone();
        let label = account.as_str().unwrap_or_default().to_owned();
        *self.totals.entry(label).or_default() += usage.tokens;
        let fields = Map::from_iter([
            ("account".to_owned(), account),
            ("provider".to_owned(), Value::from(usage.provider.clone())),
            ("tokens".to_owned(), Value::from(usage.tokens)),
            ("time".to_owned(), Value::from(usage.time)),
        ]);
        self.queue
            .extend(prepare(scrubber, settings, Channel::Usage, &fields));
    }

    pub fn flush(&mut self, settings: &Settings, outbound: &mut impl Outbound) {
        for report in self.queue.drain(..) {
            let _dropped_if_revoked = deliver(report, settings, outbound).is_err();
        }
    }

    pub fn totals(&self) -> impl Iterator<Item = (&str, u64)> {
        self.totals
            .iter()
            .map(|(account, tokens)| (account.as_str(), *tokens))
    }
}

use orbist_system1::{Failure, Savings, Spend};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Managed,
    Hook,
    Proxy,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    pub machine: String,
    pub project: String,
    pub account: String,
    pub session: String,
    pub operation: String,
    pub source: Source,
    pub timestamp: u64,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum System1Receipt {
    Delivery {
        features: Vec<String>,
        estimator: String,
        savings: Savings,
    },
    Attempt {
        id: String,
        turn: Option<String>,
        provider: String,
        model: String,
        outcome: Result<(), Failure>,
        spend: Spend,
        price_per_million: Option<u64>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub version: u16,
    pub operation: Operation,
    pub receipt: System1Receipt,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct System1Totals {
    pub saved: u64,
    pub before: u64,
    pub after: u64,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub tokens: Option<u64>,
    pub net: Option<i128>,
    pub usd_micros: Option<u64>,
    pub attempts: u64,
    pub deliveries: u64,
}
impl System1Totals {
    fn empty() -> Self {
        Self {
            saved: 0,
            before: 0,
            after: 0,
            input: Some(0),
            output: Some(0),
            tokens: Some(0),
            net: Some(0),
            usd_micros: Some(0),
            attempts: 0,
            deliveries: 0,
        }
    }

    fn add(&mut self, receipt: &System1Receipt) {
        match receipt {
            System1Receipt::Delivery { savings, .. } => {
                self.saved = self.saved.saturating_add(savings.saved);
                self.before = self.before.saturating_add(savings.before);
                self.after = self.after.saturating_add(savings.after);
                self.net = self
                    .net
                    .map(|n| n + i128::from(savings.before) - i128::from(savings.after));
                self.deliveries += 1;
            }
            System1Receipt::Attempt { spend, .. } => {
                self.attempts += 1;
                self.input = self.input.and_then(|n| n.checked_add(spend.input?));
                self.output = self.output.and_then(|n| n.checked_add(spend.output?));
                let tokens = spend.input.and_then(|i| i.checked_add(spend.output?));
                self.tokens = self.tokens.and_then(|n| n.checked_add(tokens?));
                self.net = self.net.and_then(|n| Some(n - i128::from(tokens?)));
                self.usd_micros = self
                    .usd_micros
                    .and_then(|n| n.checked_add(spend.usd_micros?));
            }
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct System1Slice {
    pub source: Source,
    pub feature: String,
    pub account: String,
}
pub fn system1_receipts(
    journal: &impl orbist_fleet::Durable,
) -> Result<Vec<(Operation, System1Receipt)>, orbist_fleet::ReplicaError> {
    Ok(super::quota::receipts(journal)?
        .into_iter()
        .map(|entry| (entry.operation, entry.receipt))
        .collect())
}
pub fn system1_totals(
    journal: &impl orbist_fleet::Durable,
    window: std::ops::Range<u64>,
    source: Option<Source>,
) -> Result<System1Totals, orbist_fleet::ReplicaError> {
    let mut totals = System1Totals::empty();
    for entry in super::quota::receipts(journal)? {
        if window.contains(&entry.operation.timestamp)
            && source.is_none_or(|s| s == entry.operation.source)
        {
            totals.add(&entry.receipt);
        }
    }
    Ok(totals)
}
pub fn system1_breakdown(
    journal: &impl orbist_fleet::Durable,
    window: std::ops::Range<u64>,
    keep: impl Fn(&Operation) -> bool,
) -> Result<std::collections::BTreeMap<System1Slice, System1Totals>, orbist_fleet::ReplicaError> {
    let mut slices = std::collections::BTreeMap::new();
    for entry in super::quota::receipts(journal)? {
        let op = &entry.operation;
        if !window.contains(&op.timestamp) || !keep(op) {
            continue;
        }
        let feature = match &entry.receipt {
            System1Receipt::Delivery { features, .. } => features.join("+"),
            System1Receipt::Attempt { .. } => "decision".to_owned(),
        };
        slices
            .entry(System1Slice {
                source: op.source,
                feature,
                account: op.account.clone(),
            })
            .or_insert_with(System1Totals::empty)
            .add(&entry.receipt);
    }
    Ok(slices)
}
