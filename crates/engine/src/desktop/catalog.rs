use std::collections::BTreeSet;

use orbist_domain::projects::ProjectId;
use orbist_fleet::{Coordinator, ReplicaError};
use serde::{Deserialize, Serialize};

use super::Journal;
use crate::{
    execution::{self, Allowance, Harness, Model, SignIn, Withdrawal},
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
    paused: bool,
    first_mate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub sign_in: SignIn,
    pub paused: bool,
    pub first_mate: bool,
    pub allowance: Allowance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountChange {
    Activate,
    Pause,
    Disconnect,
    FirstMate,
}

pub fn accounts(home: &Coordinator) -> Result<Vec<Account>, ReplicaError> {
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
            Ok(Account {
                sign_in,
                paused: held.paused,
                first_mate: held.first_mate,
                allowance,
            })
        })
        .collect()
}

pub fn change_account(
    home: &mut Coordinator,
    identity: &str,
    change: AccountChange,
) -> Result<(), ReplicaError> {
    let key = format!("{ACCOUNTS}{identity}");
    let mut held: Held = journal::get(home, &key)?.unwrap_or_default();
    match change {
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
