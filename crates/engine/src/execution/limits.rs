use crate::{journal, work::CommandLimits};
use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub silence: u64,
    pub no_progress: u64,
    pub wall_clock: Option<u64>,
    pub context: Option<u64>,
    pub commands: CommandLimits,
    pub cache_ttl: BTreeMap<String, u64>,
    pub large_input: u64,
}

impl Default for Limits {
    fn default() -> Self {
        orbist_trace::skip!("Policy defaults for journals without limits");
        Self {
            silence: 600,
            no_progress: 1800,
            wall_clock: Some(7200),
            context: None,
            commands: CommandLimits::default(),
            cache_ttl: BTreeMap::new(),
            large_input: 200_000,
        }
    }
}

impl Limits {
    #[must_use]
    pub fn tightened(mut self, request: &Self) -> Self {
        orbist_trace::skip!("Pure comparison with the trusted grant");
        self.silence = self.silence.min(request.silence);
        self.no_progress = self.no_progress.min(request.no_progress);
        self.wall_clock = self.wall_clock.into_iter().chain(request.wall_clock).min();
        self.context = self.context.into_iter().chain(request.context).min();
        self.commands.timeout = self.commands.timeout.min(request.commands.timeout);
        self.commands.max_rss = self.commands.max_rss.min(request.commands.max_rss);
        self
    }

    pub(super) fn expiry(
        &self,
        elapsed: u64,
        silence: u64,
        idle: u64,
        warning: bool,
    ) -> Option<&'static str> {
        orbist_trace::skip!("Monotonic comparisons on every native driver poll");
        [
            (self.wall_clock, elapsed, "TimedOut: wall clock"),
            (Some(self.silence), silence, "TimedOut: silence"),
            (Some(self.no_progress), idle, "Stalled: no progress"),
        ]
        .into_iter()
        .find_map(|(limit, age, reason)| {
            let seconds = limit?;
            (age >= if warning {
                seconds - seconds.div_ceil(5)
            } else {
                seconds
            })
            .then_some(reason)
        })
    }
}

pub fn configure(
    journal: &mut impl Durable,
    task: Option<&str>,
    limits: &Limits,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("limits.configured","task":task);
    journal.record(&[journal::put(
        task.map_or_else(
            || "limits/default".to_owned(),
            |id| format!("limits/task/{id}"),
        ),
        limits,
    )?])
}

pub fn tighten(
    journal: &mut impl Durable,
    task: &str,
    requested: &Limits,
) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Only the effective task limits are persisted by configure");
    let limits = policy(journal, task)?.tightened(requested);
    configure(journal, Some(task), &limits)
}

pub fn policy(journal: &impl Durable, task: &str) -> Result<Limits, ReplicaError> {
    orbist_trace::skip!("Read policy at dispatch and grant boundaries");
    if let Some(saved) = journal::read(journal, &format!("limits/task/{task}"))? {
        return Ok(saved);
    }
    let mut limits: Limits = journal::read(journal, "limits/default")?.unwrap_or_default();
    if journal::read::<super::Demand>(journal, &format!("demand/{task}"))?
        .is_some_and(|d| d.priority == super::Priority::Interactive)
    {
        limits.wall_clock = None;
    }
    Ok(limits)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Cache {
    pub account: String,
    pub provider: String,
    pub last_turn_at: u64,
    pub input: u64,
}

impl Cache {
    #[must_use]
    pub fn warm(&self, limits: &Limits, now: u64) -> bool {
        orbist_trace::skip!("Age comparison for route ranking");
        now.checked_sub(self.last_turn_at)
            .is_some_and(|age| age < limits.cache_ttl.get(&self.provider).copied().unwrap_or(300))
    }
}

pub fn cache(journal: &impl Durable, task: &str) -> Result<Option<Cache>, ReplicaError> {
    orbist_trace::skip!("Read last conversation usage for routing");
    journal::read(journal, &format!("cache/{task}"))
}

#[derive(Default, Serialize, Deserialize)]
pub struct Daily {
    #[serde(default)]
    entries: u64,
    pub cold: u64,
    pub large: u64,
    pub compactions: u64,
}

#[derive(Clone, Debug)]
pub enum Observation {
    Warning(Option<&'static str>),
    Input(u64),
    Compaction,
    Cold(u64),
}

pub fn observe(
    journal: &mut impl Durable,
    task: &str,
    account: &str,
    provider: &str,
    now: u64,
    event: &Observation,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("context.observed","task":task,"at":now);
    let day = now / 86400;
    let key = format!("context-day/{day}");
    let mut totals: Daily = journal::read(journal, &key)?.unwrap_or_default();
    let mut changes = Vec::new();
    let line = match event {
        Observation::Input(input) => {
            let large = *input >= policy(journal, task)?.large_input;
            totals.large += u64::from(large);
            changes.push(journal::put(
                format!("cache/{task}"),
                &Cache {
                    account: account.into(),
                    provider: provider.into(),
                    last_turn_at: now,
                    input: *input,
                },
            )?);
            format!("input {input}, large={large}")
        }
        Observation::Cold(input) => {
            totals.cold += 1;
            format!("resumed cold, estimated extra {input} tokens")
        }
        Observation::Compaction => {
            totals.compactions += 1;
            "compaction".into()
        }
        Observation::Warning(_) => return Ok(()),
    };
    totals.entries += 1;
    let index = totals.entries;
    changes.push(journal::put(key, &totals)?);
    changes.push(journal::put(
        format!("context-entry/{day}/{task}/{now}/{index}"),
        &format!("{day} {task}: {line}"),
    )?);
    journal.record(&changes)
}

pub fn usage(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::skip!("Read daily context counters and ledger lines");
    let mut lines: Vec<String> = journal::scan(journal, "context-entry/")?;
    for (key, t) in journal::entries_in::<Daily>(journal, "context-day/")? {
        lines.push(format!(
            "{key}: cold {}, large {}, compactions {}",
            t.cold, t.large, t.compactions
        ));
    }
    Ok(lines)
}

pub fn daily(journal: &impl Durable, since: u64) -> Result<Vec<(u64, Daily)>, ReplicaError> {
    orbist_trace::skip!("Read context totals for the selected usage period");
    Ok(journal::entries_in(journal, "context-day/")?
        .into_iter()
        .filter_map(|(key, value)| {
            let day = key.strip_prefix("context-day/")?.parse::<u64>().ok()?;
            (day >= since).then_some((day, value))
        })
        .collect())
}

pub(crate) fn cache_summary(
    journal: &impl Durable,
    task: &str,
    now: u64,
) -> Result<Option<String>, ReplicaError> {
    orbist_trace::skip!("Describe cache age without disclosing session contents");
    let Some(previous) = cache(journal, task)? else {
        return Ok(None);
    };
    Ok(Some(if previous.warm(&policy(journal, task)?, now) {
        "warm".into()
    } else {
        format!("cold, estimated extra {} tokens", previous.input)
    }))
}
