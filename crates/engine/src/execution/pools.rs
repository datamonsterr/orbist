use std::collections::BTreeMap;

use orbist_domain::recovery::RecoveryState;
use orbist_fleet::{Durable, ReplicaError};
use orbist_routing::accounts::{
    AccountRequest, AccountState, Barrier, Choice, UNCAPPED, rank_accounts, widest_sibling,
};
use orbist_store::Change;
use serde::{Deserialize, Serialize};

use super::{demand, in_scope};
use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    #[serde(default)]
    pub observed_at: Option<u64>,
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
    #[serde(default)]
    pub failure: Option<super::CutOff>,
    pub held: bool,
    pub offers: Vec<String>,
    pub blocked: Option<String>,
    #[serde(default)]
    resume: Option<Resume>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Resume {
    cut_off_at: u64,
    resets_at: u64,
    point: String,
}

#[derive(Debug, PartialEq)]
enum Decision {
    Arm(u64),
    Fire,
    Expire,
}

fn recovery(held: &Assignment, reset: Option<u64>, cut_off_at: u64, now: u64) -> Option<Decision> {
    orbist_trace::skip!("Pure recovery decision; resume_pool records the arm or switch");
    let Choice::Pinned {
        account,
        failover: false,
    } = choice(&held.mode)
    else {
        return None;
    };
    if !held.held || !held.cut_off || Some(account) != held.account.as_deref() {
        return None;
    }
    let reset = reset.filter(|at| *at > cut_off_at)?;
    Some(if now.saturating_sub(reset) >= 24 * 60 * 60 {
        Decision::Expire
    } else if now >= reset {
        Decision::Fire
    } else {
        Decision::Arm(reset)
    })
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

pub(crate) fn disarm_switched_pool(
    journal: &mut impl Durable,
    task: &str,
    mode: &str,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("pool.resume_disarmed", "task": task);
    if let Some(mut held) = assignment(journal, task)?
        && held.mode != mode
        && held.resume.take().is_some()
    {
        keep_assignment(journal, task, &held)?;
    }
    Ok(())
}

pub fn record_window(
    journal: &mut impl Durable,
    account: &str,
    pool: &str,
    window: Window,
    now: u64,
) -> Result<(), ReplicaError> {
    let mut known = pool_account(journal, account)?;
    orbist_trace::event!("quota.window_recorded","pool":pool);
    let windows = known.pools.entry(pool.to_owned()).or_default();
    match windows.iter_mut().find(|held| held.name == window.name) {
        Some(held) if window.observed_at.is_some() && window.observed_at >= held.observed_at => {
            *held = window;
        }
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
    orbist_trace::skip!("Account settings record the field without exposing its value");
    let mut known = pool_account(journal, account)?;
    if matches!(key, "cooldown" | "cap") && value == "off" {
        known.metrics.remove(key);
    } else {
        known.metrics.insert(key.to_owned(), value.to_owned());
    }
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
    orbist_trace::skip!("Read-only account filtering for quota-aware pool ranking");
    let mut weighed = Vec::new();
    for account in journal::scan::<PoolAccount>(journal, ACCOUNTS)? {
        if !account.pools.contains_key(pool) {
            continue;
        }
        let reading = super::standing(journal, &account.id, super::quota::wall_clock())?;
        if (reading.read_at.is_some() || account.metrics.contains_key("metered"))
            && !matches!(reading.allowance, super::Allowance::Fresh(1..))
        {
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
    orbist_trace::skip!("Pure admission barrier projection");
    let account = &known.account;
    if is(account, "enabled", "false") {
        Some(Barrier::Disabled)
    } else if is(account, "signed_in", "false") {
        Some(Barrier::SignedOut)
    } else if !known.in_scope {
        Some(Barrier::OutOfScope)
    } else if account.metrics.contains_key("cooldown")
        || number(account, "cool_until", 0_u64) > super::quota::wall_clock() / 1000
    {
        Some(Barrier::CoolingDown)
    } else if is(account, "host", "ineligible") {
        Some(Barrier::HostIneligible)
    } else {
        None
    }
}

fn states<'a>(weighed: &'a [Weighed], pool: &str, reset: Option<u64>) -> Vec<AccountState<'a>> {
    orbist_trace::skip!("Pure account state projection for ranking");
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
                    .and_then(|windows| {
                        windows
                            .iter()
                            .map(|window| {
                                if !fresh(
                                    window,
                                    reset.unwrap_or_else(|| super::quota::wall_clock() / 1000),
                                ) {
                                    0
                                } else if reset.is_some_and(|at| window.resets_at <= at) {
                                    UNCAPPED
                                } else {
                                    window.remaining
                                }
                            })
                            .min()
                    })
                    .unwrap_or(UNCAPPED),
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

fn run(
    journal: &mut impl Durable,
    task: &str,
    held: &mut Assignment,
    recovery: Vec<Change>,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("pool.run_recorded", "task": task);
    held.held = false;
    held.cut_off = false;
    held.failure = None;
    held.resume = None;
    held.blocked = None;
    held.offers.clear();
    let mut changes = vec![
        journal::put(format!("{ASSIGNMENTS}{task}"), held)?,
        journal::put(format!("pool-running/{task}"), &(task, held))?,
    ];
    changes.extend(recovery);
    journal.record(&changes)
}

pub fn select_account(
    journal: &mut impl Durable,
    task: &str,
    pool: &str,
    mode: &str,
) -> Result<Assignment, ReplicaError> {
    orbist_trace::event!("account.selected", "task": task, "pool": pool);
    let weighed = weigh(journal, pool, task)?;
    let mut candidates = states(&weighed, pool, None);
    let cache = super::limits::cache(journal, task)?;
    let warm = if let Some(cache) = &cache {
        let warm = cache.warm(
            &super::limits::policy(journal, task)?,
            super::quota::wall_clock() / 1000,
        );
        for candidate in &mut candidates {
            candidate.warm = warm && candidate.id == cache.account;
        }
        warm.then_some(cache.account.as_str())
    } else {
        None
    };
    let mut ranked: Vec<String> = rank_accounts(&candidates, request(journal, task)?, choice(mode))
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut held = assignment(journal, task)?.unwrap_or_default();
    if let Some(account) = warm
        && !held.cut_off
    {
        ranked.sort_by_key(|id| id != account);
    }
    let blocked_switch = held.cut_off && ranked.is_empty();
    held.account = ranked
        .first()
        .cloned()
        .or(held.account.filter(|_| blocked_switch));
    held.ranked = ranked;

    if blocked_switch {
        held.offers.clear();
        held.blocked = Some(NO_SIBLING.to_owned());
    } else {
        pool.clone_into(&mut held.pool);
        mode.clone_into(&mut held.mode);
    }
    if !blocked_switch && held.account.is_some() {
        run(journal, task, &mut held, vec![])?;
    } else {
        keep_assignment(journal, task, &held)?;
    }
    Ok(held)
}

pub fn register_pool(
    journal: &mut impl Durable,
    account: &str,
    pool: &str,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("pool.registered", "account": account, "pool": pool);
    let mut known = pool_account(journal, account)?;
    if !known.pools.contains_key(pool) {
        known.pools.insert(pool.into(), vec![]);
        keep_account(journal, &known)?;
    }
    Ok(())
}

pub(crate) fn fast_failure(
    journal: &mut impl Durable,
    account: &str,
    reason: &str,
    at: u64,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("account.fast_failure","at":at);
    let mut known = pool_account(journal, account)?;
    let key = format!("failure/{reason}");
    if known
        .metrics
        .get(&key)
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|last| at.saturating_sub(last) < 120)
    {
        known
            .metrics
            .insert("cool_until".into(), at.saturating_add(120).to_string());
        known.metrics.remove(&key);
    } else {
        known.metrics.insert(key, at.to_string());
    }
    keep_account(journal, &known)
}

fn fresh(window: &Window, at: u64) -> bool {
    orbist_trace::skip!("Pure provider window age check");
    window.observed_at.is_none_or(|seen| {
        at < window.resets_at
            && at.saturating_mul(1000).saturating_sub(seen) <= super::quota_ttl_ms()
    })
}

pub fn available(
    journal: &impl Durable,
    account: &str,
    pool: &str,
    now: u64,
) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only account availability check");
    let known = pool_account(journal, account)?;
    if number(&known, "cool_until", 0_u64) > now || known.metrics.contains_key("cooldown") {
        return Ok(false);
    }
    let standing = super::standing(journal, account, now.saturating_mul(1000))?;
    if (standing.read_at.is_some() || known.metrics.contains_key("metered"))
        && !matches!(standing.allowance, super::Allowance::Fresh(1..))
    {
        return Ok(false);
    }
    Ok(known.pools.get(pool).is_none_or(|windows| {
        windows
            .iter()
            .all(|w| fresh(w, now) && (w.remaining > 0 || w.resets_at <= now))
    }))
}

pub fn bind_pool(
    journal: &mut impl Durable,
    task: &str,
    account: &str,
    pool: &str,
    mode: &str,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("pool.bound", "task": task, "account": account, "pool": pool);
    register_pool(journal, account, pool)?;
    let mut held = assignment(journal, task)?.unwrap_or_default();
    held.account = Some(account.into());
    held.pool = pool.into();
    held.mode = mode.into();
    run(journal, task, &mut held, vec![])
}

#[must_use]
pub fn release_pool(task: &str) -> Change {
    orbist_trace::skip!("Pure change builder; the caller records the release");
    journal::delete(format!("pool-running/{task}"))
}

pub fn cut_off(journal: &mut impl Durable, task: &str, now: u64) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Delegates to record_cut_off, which records the cut-off");
    record_cut_off(journal, task, now, None, |_| Ok(None))
}

pub fn record_cut_off(
    journal: &mut impl Durable,
    task: &str,
    now: u64,
    failure: Option<&super::CutOff>,
    hold_change: impl FnOnce(&Assignment) -> Result<Option<Change>, ReplicaError>,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("pool.cut_off_recorded", "task": task, "now": now);
    let Some(mut held) = assignment(journal, task)? else {
        return Ok(());
    };
    let Some(exhausted) = held.account.clone() else {
        return Ok(());
    };
    if let Some(signal) = failure {
        held.pool.clone_from(&signal.pool);
        held.failure = Some(signal.clone());
    }
    let mut account = pool_account(journal, &exhausted)?;
    let windows = account.pools.entry(held.pool.clone()).or_default();
    let reported = failure.and_then(|signal| signal.resets_at);
    let reset = reported.or_else(|| {
        windows
            .iter()
            .map(|window| window.resets_at)
            .max()
            .filter(|at| *at > now && *at != u64::MAX)
    });
    if windows.is_empty() {
        windows.push(Window {
            observed_at: None,
            name: "cut-off".into(),
            remaining: 0,
            resets_at: reset.unwrap_or(u64::MAX),
        });
    }
    for window in windows {
        if let Some(at) = reported {
            window.resets_at = if window.remaining == 0 && window.resets_at != u64::MAX {
                window.resets_at.max(at)
            } else {
                at
            };
        } else if failure.is_some() && reset.is_none() {
            window.resets_at = u64::MAX;
        }
        window.remaining = 0;
    }
    held.cut_off = true;
    held.held = failure.is_some()
        || matches!(
            choice(&held.mode),
            Choice::Pinned {
                failover: false,
                ..
            }
        );
    held.resume = match recovery(&held, reset, now, now) {
        Some(Decision::Arm(resets_at)) => Some(Resume {
            cut_off_at: now,
            resets_at,
            point: super::interrupted_point(journal, task)?,
        }),
        _ => None,
    };
    let mut weighed = weigh(journal, &held.pool, task)?;
    if failure.is_some() {
        let ids = super::logins(journal)?;
        if !ids.is_empty() {
            weighed.retain(|w| {
                ids.iter()
                    .any(|login| login.owned && login.account == w.account.id)
            });
        }
    }
    held.offers = widest_sibling(
        &states(&weighed, &held.pool, None),
        request(journal, task)?,
        &exhausted,
    )
    .map(|sibling| format!("Switch to {sibling}"))
    .into_iter()
    .collect();
    if held.offers.is_empty() {
        held.blocked = Some(NO_SIBLING.into());
    }
    let mut changes = vec![
        release_pool(task),
        journal::put(format!("{ACCOUNTS}{exhausted}"), &account)?,
        journal::put(format!("{ASSIGNMENTS}{task}"), &held)?,
    ];
    changes.extend(hold_change(&held)?);
    journal.record(&changes)
}

pub fn next_turn(journal: &mut impl Durable, task: &str, point: &str) -> Result<(), ReplicaError> {
    orbist_trace::event!("pool.turn_started", "task": task, "point": point);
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
            &states(&weighed, &held.pool, None),
            request(journal, task)?,
            &exhausted,
        )
        .map(str::to_owned);
        match sibling {
            Some(sibling) if may_switch => {
                held.account = Some(sibling);
            }
            _ => {
                held.held = true;
                if let Some(resume) = &mut held.resume {
                    point.clone_into(&mut resume.point);
                }
                return keep_assignment(journal, task, &held);
            }
        }
    }
    dispatch_turn(journal, task, held, point, vec![])
}

fn dispatch_turn(
    journal: &mut impl Durable,
    task: &str,
    mut held: Assignment,
    point: &str,
    recovery: Vec<Change>,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("pool.turn_dispatched", "task": task, "point": point);
    if let Some(account) = &held.account {
        held.turns.push(format!("{account}:{point}"));
    }
    run(journal, task, &mut held, recovery)
}

pub fn resume_pools(journal: &mut impl Durable, now: u64) -> Result<(), ReplicaError> {
    orbist_trace::event!("pools.resume_swept", "now": now);
    for task in held_assignments(journal)? {
        resume_pool(journal, &task, now, None, vec![])?;
    }
    Ok(())
}

pub(crate) fn resume_pool(
    journal: &mut impl Durable,
    task: &str,
    now: u64,
    eligible: Option<&[String]>,
    mut changes: Vec<Change>,
) -> Result<(), ReplicaError> {
    orbist_trace::event!("pool.resume_evaluated", "task": task, "now": now);
    let Some(mut held) = assignment(journal, task)?.filter(|a| a.held && a.cut_off) else {
        return Ok(());
    };
    let armed = held.resume.is_some();
    let point = if let Some(arm) = held.resume.take() {
        match recovery(&held, Some(arm.resets_at), arm.cut_off_at, now) {
            Some(Decision::Arm(_)) => return Ok(()),
            Some(Decision::Fire) => {
                if let Some(account) = &held.account
                    && !available(journal, account, &held.pool, now)?
                {
                    return Ok(());
                }
                arm.point
            }
            _ => return keep_assignment(journal, task, &held),
        }
    } else if held.failure.is_some()
        && !matches!(
            choice(&held.mode),
            Choice::Pinned {
                failover: false,
                ..
            }
        )
    {
        super::interrupted_point(journal, task)?
    } else {
        return Ok(());
    };
    let mut weighed = weigh(journal, &held.pool, task)?;
    if let Some(ids) = eligible {
        weighed.retain(|w| ids.contains(&w.account.id));
    }
    let selection = match choice(&held.mode) {
        pin @ Choice::Pinned {
            failover: false, ..
        } => pin,
        Choice::Auto | Choice::Pinned { failover: true, .. } => {
            weighed.retain(|w| Some(&w.account.id) != held.account.as_ref());
            Choice::Auto
        }
    };
    let ranked = rank_accounts(
        &states(&weighed, &held.pool, Some(now)),
        request(journal, task)?,
        selection,
    );
    if let Some(account) = ranked.first()
        && let Ok(change) = super::recovery_change(journal, task, RecoveryState::Interrupted)?
    {
        let mut restored = pool_account(journal, account)?;
        if let Some(windows) = restored.pools.get_mut(&held.pool) {
            windows.retain(|w| w.resets_at > now);
            changes.push(journal::put(format!("{ACCOUNTS}{account}"), &restored)?);
        }
        held.account = Some((*account).into());
        changes.push(change);
        return dispatch_turn(journal, task, held, &point, changes);
    }
    if armed {
        keep_assignment(journal, task, &held)?;
    }
    Ok(())
}

pub fn held_assignments(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::skip!("Read-only list of held assignments");
    Ok(journal::entries_in::<Assignment>(journal, ASSIGNMENTS)?
        .into_iter()
        .filter(|(_, held)| held.held)
        .map(|(key, _)| key[ASSIGNMENTS.len()..].to_owned())
        .collect())
}

#[cfg(test)]
mod tests;
