use orbist_domain::projects::NavigationTarget;
use orbist_fleet::{Coordinator, Job, MemberStatus, ReplicaError};
use orbist_protocol::NodeKey;
use orbist_store::Scope;
use serde::Deserialize;
use std::collections::BTreeMap;

use super::catalog::Ledger;
use super::{Journal, projects};
use crate::{
    execution::{self, Routed},
    journal,
    work::{self, Task},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub node: NodeKey,
    pub status: MemberStatus,
}

#[derive(Deserialize)]
struct Keyed {
    id: NodeKey,
}

pub fn members(home: &Coordinator) -> Result<Vec<Member>, ReplicaError> {
    Ok(home
        .records(Scope::Devices)?
        .into_iter()
        .filter_map(|record| serde_json::from_value::<Keyed>(record.value).ok())
        .filter_map(|keyed| {
            let status = home.status(&keyed.id, home.now())?;
            (status.liveness != orbist_fleet::Liveness::Revoked).then_some(Member {
                node: keyed.id,
                status,
            })
        })
        .collect())
}

pub fn jobs(home: &Coordinator) -> Result<Vec<Job>, ReplicaError> {
    journal::list(home, "job/")
}

pub fn remove_job(home: &mut Coordinator, scope: &str, pid: u32) -> Result<(), ReplicaError> {
    home.commit_with(None, &[journal::delete(format!("job/{scope}/{pid}"))])
        .map_err(|_| ReplicaError::Unreplicated)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spend {
    pub account: String,
    pub charge: String,
    pub cost: u64,
    pub at: Option<u64>,
    pub money: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyUsage {
    pub day: u64,
    pub tokens: u64,
    pub money: Option<u64>,
}

const DAY: u64 = 86_400_000;

pub fn usage_by_day(home: &Coordinator) -> Result<Vec<DailyUsage>, ReplicaError> {
    let mut days = BTreeMap::<u64, DailyUsage>::new();
    for spend in spends(home)? {
        let Some(at) = spend.at else { continue };
        let used = days.entry(at / DAY).or_insert(DailyUsage {
            day: at / DAY,
            tokens: 0,
            money: None,
        });
        used.tokens = used.tokens.saturating_add(spend.cost);
        if let Some(money) = spend.money {
            used.money = Some(used.money.unwrap_or_default().saturating_add(money));
        }
    }
    Ok(days.into_values().collect())
}

pub fn spends(home: &Coordinator) -> Result<Vec<Spend>, ReplicaError> {
    Ok(journal::entries::<Ledger>(home, "quota/")?
        .into_iter()
        .flat_map(|(key, ledger)| {
            let account = key.trim_start_matches("quota/").to_owned();
            let stamps = ledger.stamps;
            ledger
                .charges
                .into_iter()
                .zip(ledger.costs)
                .map(move |(charge, cost)| {
                    let stamp = stamps.get(&charge);
                    Spend {
                        account: account.clone(),
                        at: stamp.map(|stamp| stamp.at),
                        money: stamp.and_then(|stamp| stamp.money),
                        charge,
                        cost,
                    }
                })
        })
        .collect())
}

#[derive(Debug, Clone)]
pub struct Trace {
    pub task: Task,
    pub routed: Option<Routed>,
    pub evidence: Vec<String>,
    pub tokens: u64,
    pub finished: bool,
}

pub fn traces(home: &mut Coordinator) -> Result<Vec<Trace>, ReplicaError> {
    let spent = spends(home)?;
    let finished = work::finished_tasks(home)?;
    let mut targets = vec![NavigationTarget::Global];
    targets.extend(
        projects(home)?
            .into_iter()
            .map(|project| NavigationTarget::Project(project.id)),
    );
    let mut traces = Vec::new();
    for target in targets {
        for task in work::tasks(home, target)? {
            let routed = execution::routed(&Journal(home), &task.id.0)?;
            let evidence = work::evidence(home, &task.id)?;
            let tokens: u64 = spent
                .iter()
                .filter(|spend| spend.charge == task.id.0)
                .map(|spend| spend.cost)
                .sum();
            let finished = finished.contains(&task.id.0);
            if routed.is_none() && evidence.is_empty() && tokens == 0 && !finished {
                continue;
            }
            traces.push(Trace {
                task,
                routed,
                evidence,
                tokens,
                finished,
            });
        }
    }
    Ok(traces)
}
