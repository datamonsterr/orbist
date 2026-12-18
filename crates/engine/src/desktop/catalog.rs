use std::collections::BTreeSet;

use orbist_domain::projects::ProjectId;
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::NodeKey;
use serde::{Deserialize, Serialize};

use super::{Journal, members};
use crate::{
    execution::{
        self, Allowance, Harness, Installed, Lease, Model, Programs, SignIn, Withdrawal,
        mask_account_label, normalize_cli_version,
    },
    journal,
    work::Integration,
};

const ACCOUNTS: &str = "desktop/account/";
const SECRETS: &str = "desktop/secret/";
const RULES: &str = "desktop/rule/";

fn commit(home: &mut Coordinator, changes: &[orbist_store::Change]) -> Result<(), ReplicaError> {
    home.commit_with(None, changes)
        .map_err(|_| ReplicaError::Unreplicated)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Listed {
    pub integration: Integration,
    pub enabled: bool,
    pub disabled_actions: BTreeSet<String>,
}

pub fn integrations(home: &Coordinator) -> Result<Vec<Listed>, ReplicaError> {
    journal::list(home, "integration/")
}

pub fn remove_integration(home: &mut Coordinator, name: &str) -> Result<(), ReplicaError> {
    commit(home, &[journal::delete(format!("integration/{name}"))])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runbook {
    pub project: ProjectId,
    pub name: String,
    pub steps: String,
    pub enabled: bool,
}

#[derive(Deserialize)]
struct Book {
    name: String,
    steps: String,
    enabled: bool,
}

pub fn runbooks(home: &Coordinator) -> Result<Vec<Runbook>, ReplicaError> {
    Ok(journal::entries::<Book>(home, "runbook/")?
        .into_iter()
        .filter_map(|(key, book)| {
            let project = key.split('/').nth(1)?.parse().ok()?;
            Some(Runbook {
                project: ProjectId(project),
                name: book.name,
                steps: book.steps,
                enabled: book.enabled,
            })
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Slot {
    pub name: String,
    pub harness: Harness,
    pub model: Model,
    pub vanished: bool,
}

pub fn slots(home: &Coordinator) -> Result<Vec<Slot>, ReplicaError> {
    journal::list(home, "slot/")
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Held {
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    first_mate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub sign_in: SignIn,
    pub label: String,
    pub cli_version: Option<String>,
    pub holder: Option<String>,
    pub machines: Vec<String>,
    pub paused: bool,
    pub reserved: bool,
    pub cooling: bool,
    pub cap: Option<std::num::NonZeroU8>,
    pub first_mate: bool,
    pub allowance: Allowance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountChange {
    Reserve(bool),
    Cooldown(bool),
    Cap(Option<std::num::NonZeroU8>),
    Activate,
    Pause,
    Disconnect,
    FirstMate,
}

fn device_barred(home: &Coordinator, key: &str, name: &str) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only check of whether a fleet computer is barred");
    let by_key: bool = journal::get(home, &format!("barred/{key}"))?.unwrap_or_default();
    if by_key || key == name {
        return Ok(by_key);
    }
    Ok(journal::get(home, &format!("barred/{name}"))?.unwrap_or_default())
}

fn fleet_computers(home: &Coordinator) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::skip!("Read-only enumeration of eligible work-running fleet computers");
    let mut seen = BTreeSet::new();
    let mut computers = Vec::new();
    let local = home.identity();
    if !device_barred(home, &local.node_key.0, &local.device_name)?
        && seen.insert(local.device_name.clone())
    {
        computers.push(local.device_name.clone());
    }
    let mut peers: Vec<(NodeKey, String)> = members(home)?
        .into_iter()
        .filter(|member| member.node != local.node_key && member.status.role.runs_work())
        .map(|member| {
            let name = home
                .member_name(&member.node)
                .unwrap_or(&member.node.0)
                .to_owned();
            (member.node, name)
        })
        .collect();
    peers.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    for (node, name) in peers {
        if !device_barred(home, &node.0, &name)? && seen.insert(name.clone()) {
            computers.push(name);
        }
    }
    Ok(computers)
}

fn resolve_holder(home: &Coordinator, lease: &Lease) -> Option<String> {
    orbist_trace::skip!("Pure resolution of a lease holder to a computer name");
    let raw = lease.holder.trim();
    if raw.is_empty() {
        return None;
    }
    let local = home.identity();
    if raw == local.node_key.0 {
        return Some(local.device_name.clone());
    }
    if let Some(name) = home.member_name(&NodeKey(raw.to_owned())) {
        return Some(name.to_owned());
    }
    Some(raw.to_owned())
}

fn eligible_machines(
    home: &Coordinator,
    computers: &[String],
    lease: Option<&Lease>,
    holder: Option<&str>,
) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::skip!("Read-only calculation of eligible computers for an account");
    if let Some(lease) = lease
        && lease.bound
    {
        let Some(holder_name) = holder else {
            return Ok(Vec::new());
        };
        if !computers.iter().any(|name| name == holder_name)
            || device_barred(home, lease.holder.trim(), holder_name)?
        {
            return Ok(Vec::new());
        }
        return Ok(vec![holder_name.to_owned()]);
    }
    Ok(computers.to_vec())
}

fn discovered_version(
    discovered: &[(String, Vec<Installed>)],
    harness: Harness,
    holder: Option<&str>,
    lease: Option<&Lease>,
    local_name: &str,
) -> Option<String> {
    orbist_trace::skip!("Pure lookup of a discovered CLI version from fleet reports");
    let targets: Vec<&str> = holder
        .into_iter()
        .chain(lease.map(|held| held.holder.as_str()))
        .chain(holder.is_none().then_some(local_name))
        .collect();
    for (machine, installed) in discovered {
        if !targets.iter().any(|target| *target == machine) {
            continue;
        }
        if let Some(version) = installed
            .iter()
            .find(|entry| entry.harness == harness)
            .and_then(|entry| normalize_cli_version(&entry.version))
        {
            return Some(version);
        }
    }
    None
}

pub fn accounts(home: &Coordinator) -> Result<Vec<Account>, ReplicaError> {
    orbist_trace::skip!("Read-only projection of connected accounts and fleet placement");
    let computers = fleet_computers(home)?;
    let discovered = execution::discoveries(home)?;
    let local_name = home.identity().device_name.as_str();
    journal::list::<SignIn>(home, "sign-in/")?
        .into_iter()
        .map(|sign_in| {
            let held: Held =
                journal::get(home, &format!("{ACCOUNTS}{}", sign_in.identity))?.unwrap_or_default();
            let spent: Option<Ledger> = journal::get(home, &format!("quota/{}", sign_in.identity))?;
            let allowance = spent
                .and_then(|ledger| Some((ledger.sample?, ledger.fresh)))
                .map_or(Allowance::Unknown, |(sample, fresh)| {
                    if fresh {
                        Allowance::Fresh(sample.remaining)
                    } else {
                        Allowance::Stale(sample.remaining)
                    }
                });
            let lease: Option<Lease> = journal::get(home, &format!("lease/{}", sign_in.identity))?;
            let holder = lease.as_ref().and_then(|held| resolve_holder(home, held));
            let machines = eligible_machines(home, &computers, lease.as_ref(), holder.as_deref())?;
            let cli_version = normalize_cli_version(&sign_in.version).or_else(|| {
                discovered_version(
                    &discovered,
                    sign_in.harness,
                    holder.as_deref(),
                    lease.as_ref(),
                    local_name,
                )
            });
            let label = mask_account_label(sign_in.method, &sign_in.identity);
            let pool: execution::PoolAccount =
                journal::get(home, &format!("pool-account/{}", sign_in.identity))?
                    .unwrap_or_default();
            Ok(Account {
                reserved: pool
                    .metrics
                    .get("reserve")
                    .is_some_and(|v| v == "interactive"),
                cooling: pool.metrics.contains_key("cooldown"),
                cap: pool.metrics.get("cap").and_then(|v| v.parse().ok()),
                sign_in,
                label,
                cli_version,
                holder,
                machines,
                paused: held.paused,
                first_mate: held.first_mate,
                allowance,
            })
        })
        .collect()
}

pub fn refresh_account_versions(
    home: &mut Coordinator,
    programs: &Programs,
) -> Result<bool, ReplicaError> {
    let mut changes = Vec::new();
    for (key, mut sign_in) in journal::entries::<SignIn>(home, "sign-in/")? {
        if normalize_cli_version(&sign_in.version).is_some() {
            continue;
        }
        let Some(version) = execution::probe_harness_version(programs, sign_in.harness)
            .and_then(|found| normalize_cli_version(&found))
        else {
            continue;
        };
        sign_in.version = version;
        changes.push(journal::put(key, &sign_in)?);
    }
    if changes.is_empty() {
        orbist_trace::event!("account.versions_refreshed", "updated": 0);
        return Ok(false);
    }
    let updated = changes.len();
    commit(home, &changes)?;
    orbist_trace::event!("account.versions_refreshed", "updated": updated);
    Ok(true)
}

fn set_pool_metric(
    home: &mut Coordinator,
    identity: &str,
    metric: &str,
    value: Option<String>,
) -> Result<(), ReplicaError> {
    let mut pool = execution::pool_account(&Journal(home), identity)?;
    let enabled = value.is_some();
    if let Some(value) = value {
        pool.metrics.insert(metric.into(), value);
    } else {
        pool.metrics.remove(metric);
    }
    commit(
        home,
        &[journal::put(format!("pool-account/{identity}"), &pool)?],
    )?;
    orbist_trace::event!("account.pool_changed", "metric": metric, "enabled": enabled);
    Ok(())
}

pub fn change_account(
    home: &mut Coordinator,
    identity: &str,
    change: AccountChange,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("account.change_requested");
    let key = format!("{ACCOUNTS}{identity}");
    let mut held: Held = journal::get(home, &key)?.unwrap_or_default();
    match change {
        AccountChange::Reserve(on) => {
            return set_pool_metric(
                home,
                identity,
                "reserve",
                on.then(|| "interactive".to_owned()),
            );
        }
        AccountChange::Cooldown(on) => {
            return set_pool_metric(home, identity, "cooldown", on.then(|| "manual".to_owned()));
        }
        AccountChange::Cap(cap) => {
            return set_pool_metric(home, identity, "cap", cap.map(|n| n.to_string()));
        }
        AccountChange::Activate => {
            held.paused = false;
            commit(home, &[journal::delete(format!("withdrawn/{identity}"))])?;
        }
        AccountChange::Pause => {
            held.paused = true;
            execution::withdraw_account(&mut Journal(home), identity, Withdrawal::Disabled)?;
        }
        AccountChange::Disconnect => {
            execution::withdraw_account(&mut Journal(home), identity, Withdrawal::Removed)?;
            let signed: Vec<_> = journal::entries::<SignIn>(home, "sign-in/")?
                .into_iter()
                .filter(|(_, sign_in)| sign_in.identity == identity)
                .map(|(key, _)| journal::delete(key))
                .collect();
            commit(home, &signed)?;
        }
        AccountChange::FirstMate => {
            let others: Vec<_> = journal::entries::<Held>(home, ACCOUNTS)?
                .into_iter()
                .map(|(key, held)| {
                    journal::put(
                        key,
                        &Held {
                            first_mate: false,
                            ..held
                        },
                    )
                })
                .collect::<Result<_, _>>()?;
            commit(home, &others)?;
            held.first_mate = true;
        }
    }
    commit(home, &[journal::put(key, &held)?])
}

#[derive(Deserialize)]
pub(super) struct Ledger {
    pub(super) sample: Option<execution::Sample>,
    pub(super) fresh: bool,
    pub(super) charges: Vec<String>,
    #[serde(default)]
    pub(super) costs: Vec<u64>,
    #[serde(default)]
    pub(super) stamps: std::collections::BTreeMap<String, execution::Stamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    pub name: String,
    pub use_note: String,
    pub protected: bool,
}

pub fn secrets(home: &Coordinator) -> Result<Vec<Secret>, ReplicaError> {
    journal::list(home, SECRETS)
}

pub fn save_secret(home: &mut Coordinator, secret: &Secret) -> Result<(), ReplicaError> {
    let change = journal::put(format!("{SECRETS}{}", secret.name), secret)?;
    commit(home, &[change])
}

pub fn remove_secret(home: &mut Coordinator, name: &str) -> Result<(), ReplicaError> {
    commit(home, &[journal::delete(format!("{SECRETS}{name}"))])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: u64,
    pub name: String,
    pub project: Option<u64>,
    pub when: String,
    pub what: String,
    pub only_if: String,
    pub minutes: u16,
    pub zone: String,
    pub approved: Option<String>,
}

pub fn rules(home: &Coordinator) -> Result<Vec<Rule>, ReplicaError> {
    journal::list(home, RULES)
}

pub fn save_rule(home: &mut Coordinator, rule: &Rule) -> Result<u64, ReplicaError> {
    let id = if rule.id == 0 {
        rules(home)?.iter().map(|known| known.id).max().unwrap_or(0) + 1
    } else {
        rule.id
    };
    let saved = Rule { id, ..rule.clone() };
    let change = journal::put(format!("{RULES}{id:020}"), &saved)?;
    commit(home, &[change])?;
    Ok(id)
}

pub fn remove_rule(home: &mut Coordinator, id: u64) -> Result<(), ReplicaError> {
    commit(home, &[journal::delete(format!("{RULES}{id:020}"))])
}
