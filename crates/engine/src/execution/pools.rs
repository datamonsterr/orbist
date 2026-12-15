use std::collections::BTreeMap;

use orbist_fleet::{Durable, ReplicaError};
use orbist_routing::accounts::{
    AccountRequest, AccountState, Barrier, Choice, UNCAPPED, rank_accounts, widest_sibling,
};
use serde::{Deserialize, Serialize};

use super::{demand, in_scope};
use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub name: String,
    pub remaining: u32,
    pub resets_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PoolAccount {
    pub id: String,
    pub metrics: BTreeMap<String, String>,
    pub pools: BTreeMap<String, Vec<Window>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Assignment {
    pub account: Option<String>,
    pub ranked: Vec<String>,
    pub pool: String,
    pub mode: String,
    pub turns: Vec<String>,
    pub cut_off: bool,
    pub held: bool,
    pub offers: Vec<String>,
    pub blocked: Option<String>,
}

const ACCOUNTS: &str = "pool-account/";
const ASSIGNMENTS: &str = "pool-assignment/";
const NO_SIBLING: &str = "no eligible sibling";

pub fn pool_account(journal: &impl Durable, id: &str) -> Result<PoolAccount, ReplicaError> {
    Ok(
        journal::read(journal, &format!("{ACCOUNTS}{id}"))?.unwrap_or_else(|| PoolAccount {
            id: id.to_owned(),
            ..PoolAccount::default()
        }),
    )
}

fn keep_account(journal: &mut impl Durable, account: &PoolAccount) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("{ACCOUNTS}{}", account.id), account)?])
}

pub fn assignment(journal: &impl Durable, task: &str) -> Result<Option<Assignment>, ReplicaError> {
    journal::read(journal, &format!("{ASSIGNMENTS}{task}"))
}

fn keep_assignment(
    journal: &mut impl Durable,
    task: &str,
    held: &Assignment,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("{ASSIGNMENTS}{task}"), held)?])
}

pub fn record_window(
    journal: &mut impl Durable,
    account: &str,
    pool: &str,
    window: Window,
    now: u64,
) -> Result<(), ReplicaError> {
    let mut known = pool_account(journal, account)?;
    let windows = known.pools.entry(pool.to_owned()).or_default();
    match windows.iter_mut().find(|held| held.name == window.name) {
        Some(held) if window.resets_at <= held.resets_at || now < held.resets_at => {
            if window.remaining >= held.remaining {
                return Ok(());
            }
            held.remaining = window.remaining;
            held.resets_at = held.resets_at.max(window.resets_at);
        }
        Some(held) => *held = window,
        None => windows.push(window),
    }
    keep_account(journal, &known)
}

pub fn record_pushed_limit(
    journal: &mut impl Durable,
    account: &str,
    pool: &str,
    remaining: u32,
    resets_at: u64,
) -> Result<(), ReplicaError> {
    let mut known = pool_account(journal, account)?;
    for window in known.pools.entry(pool.to_owned()).or_default() {
        if remaining < window.remaining {
            window.remaining = remaining;
            window.resets_at = resets_at;
        }
    }
    keep_account(journal, &known)
}

pub fn set_account_metric(
    journal: &mut impl Durable,
    account: &str,
    key: &str,
    value: &str,
) -> Result<(), ReplicaError> {
    let mut known = pool_account(journal, account)?;
    known.metrics.insert(key.to_owned(), value.to_owned());
    keep_account(journal, &known)
}

fn number<T: std::str::FromStr>(account: &PoolAccount, key: &str, default: T) -> T {
    account
        .metrics
        .get(key)
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn is(account: &PoolAccount, key: &str, value: &str) -> bool {
    account.metrics.get(key).is_some_and(|held| held == value)
}

fn running(journal: &impl Durable, account: &str, except: &str) -> Result<u32, ReplicaError> {
    let mut active = 0;
    for key in journal::scan::<(String, Assignment)>(journal, "pool-running/")? {
        if key.0 != except && key.1.account.as_deref() == Some(account) {
            active += 1;
        }
    }
    Ok(active)
}

struct Weighed {
    account: PoolAccount,
    active: u32,
    in_scope: bool,
}

fn weigh(journal: &impl Durable, pool: &str, task: &str) -> Result<Vec<Weighed>, ReplicaError> {
    let mut weighed = Vec::new();
    for account in journal::scan::<PoolAccount>(journal, ACCOUNTS)? {
        if !account.pools.contains_key(pool) {
            continue;
        }
        let scoped_elsewhere = account.metrics.contains_key("use_on");
        let active = running(journal, &account.id, task)?;
        let in_scope = !scoped_elsewhere && in_scope(journal, &account.id, task)?;
        weighed.push(Weighed {
            account,
            active,
            in_scope,
        });
    }
    Ok(weighed)
}

fn barrier(known: &Weighed) -> Option<Barrier> {
    let account = &known.account;
    if is(account, "enabled", "false") {
        Some(Barrier::Disabled)
    } else if is(account, "signed_in", "false") {
        Some(Barrier::SignedOut)
    } else if !known.in_scope {
        Some(Barrier::OutOfScope)
    } else if account.metrics.contains_key("cooldown") {
        Some(Barrier::CoolingDown)
    } else if is(account, "host", "ineligible") {
        Some(Barrier::HostIneligible)
    } else {
        None
    }
}

fn states<'a>(weighed: &'a [Weighed], pool: &str) -> Vec<AccountState<'a>> {
    weighed
        .iter()
        .map(|known| {
            let account = &known.account;
            AccountState {
                id: &account.id,
                barrier: barrier(known),
                reserved_for_interactive: is(account, "reserve", "interactive"),
                active: known.active + number(account, "active", 0),
                cap: number(account, "cap", UNCAPPED),
                headroom: account
                    .pools
                    .get(pool)
                    .and_then(|windows| windows.iter().map(|window| window.remaining).min())
                    .unwrap_or_default(),
                burn: number(account, "burn", 0),
                resets_in: number(account, "reset", 0),
                local_holder: !is(account, "holder", "remote"),
                warm: account
                    .metrics
                    .get("warm")
                    .is_some_and(|held| held != "cold"),
                priority: number(account, "priority", 0),
                last_used: number(account, "last_used", 0),
            }
        })
        .collect()
}

fn choice(mode: &str) -> Choice<'_> {
    match mode.strip_prefix("Pinned:") {
        Some(pinned) => match pinned.strip_suffix(":failover") {
            Some(account) => Choice::Pinned {
                account,
                failover: true,
            },
            None => Choice::Pinned {
                account: pinned,
                failover: false,
            },
        },
        None => Choice::Auto,
    }
}

fn request(journal: &impl Durable, task: &str) -> Result<AccountRequest, ReplicaError> {
    Ok(AccountRequest {
        interactive: task != "crew" && !task.starts_with("crew"),
        demand: demand(journal, task)?.tokens,
    })
}

fn run(journal: &mut impl Durable, task: &str, held: &Assignment) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("pool-running/{task}"), &(task, held))?])
}

pub fn select_account(
    journal: &mut impl Durable,
    task: &str,
    pool: &str,
    mode: &str,
) -> Result<Assignment, ReplicaError> {
    let weighed = weigh(journal, pool, task)?;
    let ranked: Vec<String> = rank_accounts(
        &states(&weighed, pool),
        request(journal, task)?,
        choice(mode),
    )
    .into_iter()
    .map(str::to_owned)
    .collect();
    let mut held = assignment(journal, task)?.unwrap_or_default();
    let blocked_switch = held.cut_off && ranked.is_empty();
    held.account = ranked
        .first()
        .cloned()
        .or(held.account.filter(|_| blocked_switch));
    held.ranked = ranked;
    pool.clone_into(&mut held.pool);
    mode.clone_into(&mut held.mode);
    if blocked_switch {
        held.offers.clear();
        held.blocked = Some(NO_SIBLING.to_owned());
    }
    keep_assignment(journal, task, &held)?;
    if !blocked_switch && held.account.is_some() {
        run(journal, task, &held)?;
    }
    Ok(held)
}

pub fn cut_off(journal: &mut impl Durable, task: &str) -> Result<(), ReplicaError> {
    let Some(mut held) = assignment(journal, task)? else {
        return Ok(());
    };
    let Some(exhausted) = held.account.clone() else {
        return Ok(());
    };
    let mut account = pool_account(journal, &exhausted)?;
    for window in account.pools.entry(held.pool.clone()).or_default() {
        window.remaining = 0;
    }
    keep_account(journal, &account)?;
    held.cut_off = true;
    let weighed = weigh(journal, &held.pool, task)?;
    held.offers = widest_sibling(
        &states(&weighed, &held.pool),
        request(journal, task)?,
        &exhausted,
    )
    .map(|sibling| format!("Switch to {sibling}"))
    .into_iter()
    .collect();
    keep_assignment(journal, task, &held)
}

pub fn next_turn(journal: &mut impl Durable, task: &str, point: &str) -> Result<(), ReplicaError> {
    let Some(mut held) = assignment(journal, task)? else {
        return Ok(());
    };
    if held.cut_off {
        let may_switch = !matches!(
            choice(&held.mode),
            Choice::Pinned {
                failover: false,
                ..
            }
        );
        let weighed = weigh(journal, &held.pool, task)?;
        let exhausted = held.account.clone().unwrap_or_default();
        let sibling = widest_sibling(
            &states(&weighed, &held.pool),
            request(journal, task)?,
            &exhausted,
        )
        .map(str::to_owned);
        match sibling {
            Some(sibling) if may_switch => {
                held.account = Some(sibling);
                held.cut_off = false;
                held.offers.clear();
            }
            _ => {
                held.held = true;
                return keep_assignment(journal, task, &held);
            }
        }
    }
    if let Some(account) = &held.account {
        held.turns.push(format!("{account}:{point}"));
    }
    keep_assignment(journal, task, &held)?;
    run(journal, task, &held)
}

pub fn held_assignments(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    let mut held = Vec::new();
    for (task, known) in journal::scan::<(String, Assignment)>(journal, "pool-running/")? {
        if assignment(journal, &task)?.is_some_and(|current| current.held) || known.held {
            held.push(task);
        }
    }
    Ok(held)
}
