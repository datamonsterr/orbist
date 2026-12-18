use super::judgment::{Judge, provider::TierPlan};
use orbist_fleet::{Durable, ReplicaError};
use orbist_routing::routes::{self, Job, Kind, Level, Mode, Rotation, Route, Rule, Stage, Table};
use orbist_system1::{Candidate, Tier};
use serde::{Deserialize, Serialize};

use super::{Allowance, quota, routing::withdrawn};
use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteOption {
    pub local: bool,
    pub account: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteJob {
    pub mode: String,
    pub level: String,
    pub stage: String,
    pub budget: Option<u64>,
    pub estimate: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub account: String,
    pub model: String,
    pub comparison: Option<(String, String)>,
    pub skipped: Vec<String>,
    pub cache: Option<String>,
    pub certainty: String,
    pub waiting_for_quota: bool,
}

impl Decision {
    #[must_use]
    pub fn explanation(&self, job: &RouteJob) -> Vec<String> {
        let mut fields = vec![
            job.mode.clone(),
            self.account.clone(),
            self.model.clone(),
            job.level.clone(),
            job.stage.clone(),
            self.certainty.clone(),
        ];
        orbist_trace::skip!("Read-only routing explanation");
        fields.extend(self.cache.clone());
        fields.extend(
            self.skipped
                .iter()
                .map(|reason| format!("skipped:{reason}")),
        );
        if let Some((account, model)) = &self.comparison {
            fields.push(format!("comparison:{account}:{model}"));
        }
        if self.waiting_for_quota {
            fields.push("wait:quota".to_owned());
        }
        fields
    }
}

const OPTIONS: &str = "route-options";
const CANDIDATES: &str = "route-candidates/";
const USAGE: &str = "route-usage/";

pub fn route_options(journal: &impl Durable) -> Result<Vec<RouteOption>, ReplicaError> {
    Ok(journal::read(journal, OPTIONS)?.unwrap_or_default())
}

pub fn add_route_option(
    journal: &mut impl Durable,
    option: RouteOption,
) -> Result<(), ReplicaError> {
    let mut known: Vec<RouteOption> = journal::read(journal, OPTIONS)?.unwrap_or_default();
    known.retain(|held| held.account != option.account);
    known.push(option);
    journal.record(&[journal::put(OPTIONS.to_owned(), &known)?])
}

pub fn route_candidates(
    journal: &impl Durable,
    account: &str,
) -> Result<Vec<Candidate>, ReplicaError> {
    Ok(journal::read(journal, &format!("{CANDIDATES}{account}"))?.unwrap_or_default())
}

pub fn keep_route_candidates(
    journal: &mut impl Durable,
    account: &str,
    candidates: &[Candidate],
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("{CANDIDATES}{account}"), &candidates)?])
}

pub fn routing_mode(journal: &impl Durable) -> Result<Option<String>, ReplicaError> {
    orbist_trace::skip!("Reads the persisted routing preference without taking a turn");
    journal::read(journal, "routing-mode")
}

pub fn set_routing_mode(journal: &mut impl Durable, mode: &str) -> Result<(), ReplicaError> {
    journal.record(&[journal::put("routing-mode".into(), &mode)?])?;
    orbist_trace::event!("routing.mode_changed","mode":mode);
    Ok(())
}

pub fn route_job(journal: &impl Durable, task: &str) -> Result<Option<RouteJob>, ReplicaError> {
    orbist_trace::skip!("Combines saved jobs with the current routing preference");
    let mut job: Option<RouteJob> = journal::read(journal, &format!("route-job/{task}"))?;
    if let Some(job) = &mut job
        && let Some(mode) = routing_mode(journal)?
    {
        job.mode = mode;
    }
    Ok(job)
}

pub fn keep_route_job(
    journal: &mut impl Durable,
    task: &str,
    job: &RouteJob,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("route-job/{task}"), job)?])
}

fn level(name: &str) -> Level {
    match name {
        "low" => Level::Low,
        "medium" => Level::Medium,
        _ => Level::High,
    }
}

fn stage(name: &str) -> Stage {
    match name {
        "plan" => Stage::Plan,
        "verify" => Stage::Verify,
        _ => Stage::Build,
    }
}

fn mode(name: &str) -> Mode {
    match name {
        "Active" => Mode::Active,
        "Preview" => Mode::Preview,
        _ => Mode::Upstream,
    }
}

fn certainty(journal: &impl Durable, account: &str) -> Result<(String, bool), ReplicaError> {
    orbist_trace::skip!("Derives route certainty from the time-aware ledger");
    Ok(
        match quota::standing(journal, account, quota::wall_clock())?.allowance {
            Allowance::Unknown => ("unknown".to_owned(), true),
            Allowance::Stale(_) => ("stale".to_owned(), true),
            Allowance::Fresh(0) => ("exhausted".to_owned(), true),
            Allowance::Fresh(left) => (format!("known:{left}"), false),
        },
    )
}

fn route(option: &RouteOption) -> Route<'_> {
    Route {
        model: &option.model,
        account: &option.account,
    }
}

pub fn decide_route(journal: &impl Durable, task: &str) -> Result<Option<Decision>, ReplicaError> {
    orbist_trace::skip!("Read-only route at the current clock");
    decide_route_at(journal, task, quota::wall_clock() / 1000)
}

fn prefer_resume(
    journal: &impl Durable,
    task: &str,
    now: u64,
    usable: &mut [&RouteOption],
) -> Result<Option<String>, ReplicaError> {
    orbist_trace::skip!("Rank eligible routes without changing membership");
    let Some(cache) = super::limits::cache(journal, task)? else {
        return Ok(None);
    };
    if !cache.warm(&super::limits::policy(journal, task)?, now) {
        return Ok(Some(format!(
            "cold, estimated extra {} tokens",
            cache.input
        )));
    }
    if super::available(journal, &cache.account, &cache.provider, now)?
        && !matches!(
            quota::standing(journal, &cache.account, now.saturating_mul(1000))?.allowance,
            Allowance::Fresh(0)
        )
    {
        usable.sort_by_key(|option| option.account != cache.account);
    }
    Ok(Some("warm".into()))
}

pub fn decide_route_at(
    journal: &impl Durable,
    task: &str,
    now: u64,
) -> Result<Option<Decision>, ReplicaError> {
    orbist_trace::skip!("Read-only route ranking at supplied clock");
    let Some(job) = route_job(journal, task)? else {
        return Ok(None);
    };
    let options: Vec<RouteOption> = journal::read(journal, OPTIONS)?.unwrap_or_default();
    let mut skipped = Vec::new();
    let mut usable = Vec::new();
    for option in &options {
        match withdrawn(journal, &option.account)? {
            Some(withdrawal) => skipped.push(withdrawal.reason().to_owned()),
            None => usable.push(option),
        }
    }
    let cache = prefer_resume(journal, task, now, &mut usable)?;
    let table = Table {
        rules: vec![Rule {
            kind: Kind::Implementation,
            level: None,
            stage: None,
            pool: usable
                .iter()
                .filter(|option| option.local)
                .map(|&option| route(option))
                .collect(),
        }],
        decision: Route {
            model: "",
            account: "",
        },
    };
    let Some(upstream) = usable.iter().find(|option| !option.local) else {
        return Ok(None);
    };
    let request = Job {
        kind: Kind::Implementation,
        level: level(&job.level),
        stage: stage(&job.stage),
        author: None,
    };
    let Some(outcome) = routes::execute(
        &table,
        &mut Rotation::default(),
        &request,
        mode(&job.mode),
        route(upstream),
    ) else {
        return Ok(None);
    };
    let (certainty, waiting_for_quota) = certainty(journal, outcome.executes.account)?;
    Ok(Some(Decision {
        cache,
        account: outcome.executes.account.to_owned(),
        model: outcome.executes.model.to_owned(),
        comparison: outcome
            .comparison
            .map(|route| (route.account.to_owned(), route.model.to_owned())),
        skipped,
        certainty,
        waiting_for_quota,
    }))
}

pub fn record_route_usage(
    journal: &mut impl Durable,
    task: &str,
    amount: u64,
) -> Result<(), ReplicaError> {
    let Some(decision) = decide_route(journal, task)? else {
        return Ok(());
    };
    let line = format!("{task}:{}:{}:{amount}", decision.account, decision.model);
    journal.record(&[journal::put(format!("{USAGE}{task}"), &line)?])
}

pub fn usage_report(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::skip!("Read recorded route and context usage");
    let mut lines: Vec<String> = journal::scan(journal, USAGE)?;
    lines.extend(super::limits::usage(journal)?);
    Ok(lines)
}

fn complexity(level: &str) -> Tier {
    match level {
        "low" => Tier::Low,
        "medium" => Tier::Medium,
        _ => Tier::High,
    }
}

pub fn decide_route_with(
    journal: &mut impl Durable,
    task: &str,
    small: &mut dyn Judge,
) -> Result<Option<Decision>, ReplicaError> {
    if !small.tiers_enabled() {
        return decide_route(journal, task);
    }
    let Some(job) = route_job(journal, task)? else {
        return Ok(None);
    };
    let options: Vec<RouteOption> = journal::read(journal, OPTIONS)?.unwrap_or_default();
    let mut skipped = Vec::new();
    let mut usable = Vec::new();
    for option in &options {
        match withdrawn(journal, &option.account)? {
            Some(withdrawal) => skipped.push(withdrawal.reason().to_owned()),
            None => usable.push(option),
        }
    }
    orbist_trace::skip!("Route selection uses the same cache age as the default path");
    let cache = prefer_resume(journal, task, quota::wall_clock() / 1000, &mut usable)?;
    let Some(upstream) = usable.iter().find(|option| !option.local).copied() else {
        return Ok(None);
    };
    let mut candidates = route_candidates(journal, &upstream.account)?;
    if !candidates.iter().any(|c| c.id == upstream.model) {
        candidates.push(Candidate {
            id: upstream.model.clone(),
            tier: Tier::Premium,
            family: None,
        });
    }
    let plan = TierPlan {
        mode: mode(&job.mode),
        upstream: route(upstream),
        pin: None,
        subject: task,
        complexity: Some(complexity(&job.level)),
        family: None,
        policy_revision: super::policy_revision(journal, "route")?,
    };
    let Some(outcome) = plan.route(journal, small, &candidates, |candidate| {
        usable.iter().any(|o| o.account == candidate.account)
    })?
    else {
        return Ok(None);
    };
    let (certainty, waiting_for_quota) = certainty(journal, outcome.executes.account)?;
    Ok(Some(Decision {
        cache,
        account: outcome.executes.account.to_owned(),
        model: outcome.executes.model.to_owned(),
        comparison: outcome
            .comparison
            .map(|route| (route.account.to_owned(), route.model.to_owned())),
        skipped,
        certainty,
        waiting_for_quota,
    }))
}
