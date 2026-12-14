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
