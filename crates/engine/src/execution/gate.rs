use super::effects::unknown_key;
use orbist_domain::recovery::EffectOutcome;
use orbist_fleet::{Coordinator, Durable, OrderError, ReplicaError, spending, standing};
use orbist_policy::{Grant, Lifetime, Operation, Permission};
use orbist_protocol::{PeerIdentity, Refusal, Timestamp};
use secrecy::SecretString;

use super::custody::{Custodian, CustodyError, Handle};
use serde::{Deserialize, Serialize};

use super::effects::{
    Admission, EffectError, EffectRecord, ExternalService, commit_intent, effect, invoke,
};
use crate::journal;

#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub effect: &'a str,
    pub operation: &'a Operation,
    pub peer: &'a PeerIdentity,
    pub now: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Ruling {
    permission: Permission,
    revision: u64,
}

impl Default for Ruling {
    fn default() -> Self {
        Self {
            permission: Permission::Ask,
            revision: 1,
        }
    }
}

pub trait Authority {
    fn identity(&self) -> &PeerIdentity;

    #[allow(clippy::missing_errors_doc)]
    fn confirms(&self, peer: &PeerIdentity) -> Result<(), Refusal>;

    fn now(&self) -> Timestamp;
}

impl Authority for Coordinator {
    fn identity(&self) -> &PeerIdentity {
        self.identity()
    }

    fn confirms(&self, peer: &PeerIdentity) -> Result<(), Refusal> {
        self.confirms(peer)
    }

    fn now(&self) -> Timestamp {
        self.now()
    }
}

struct Cleared {
    scope: String,
    now: u64,
    needs_approval: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Consent {
    #[error("withheld")]
    Withheld,
    #[error("denied")]
    Denied,
    #[error("timeout")]
    Timeout,
    #[error("unavailable")]
    Unavailable,
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("policy denies this operation")]
    Denied,
    #[error("authority could not be verified at invocation")]
    Unverifiable,
    #[error("the operation is pinned to another device")]
    Pin,
    #[error("the policy changed since this operation was built")]
    Stale,
    #[error("consent was {0}")]
    Consent(Consent),
    #[error(transparent)]
    Custody(#[from] CustodyError),
    #[error(transparent)]
    Order(#[from] OrderError),
    #[error(transparent)]
    Effect(#[from] EffectError),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

pub fn scope_of(operation: &Operation) -> Result<String, serde_json::Error> {
    serde_json::to_string(operation)
}

fn consent_key(effect: &str) -> String {
    format!("consent/{effect}")
}

fn always_key(scope: &str) -> String {
    format!("always:{scope}")
}

fn ruling_key(action: &str) -> String {
    format!("ruling/{action}")
}

fn ruling(journal: &impl Durable, action: &str) -> Result<Ruling, ReplicaError> {
    Ok(journal::read(journal, &ruling_key(action))?.unwrap_or_default())
}

pub fn policy_revision(journal: &impl Durable, action: &str) -> Result<u64, ReplicaError> {
    Ok(ruling(journal, action)?.revision)
}

pub fn permit(
    journal: &mut impl Durable,
    action: &str,
    permission: Permission,
) -> Result<(), ReplicaError> {
    let current = ruling(journal, action)?;
    if current.permission == permission {
        return Ok(());
    }
    let next = Ruling {
        permission,
        revision: current.revision + 1,
    };
    journal.record(&[journal::put(ruling_key(action), &next)?])
}

pub fn revise_policy(journal: &mut impl Durable, action: &str) -> Result<u64, ReplicaError> {
    let current = ruling(journal, action)?;
    let next = Ruling {
        revision: current.revision + 1,
        ..current
    };
    journal.record(&[journal::put(ruling_key(action), &next)?])?;
    Ok(next.revision)
}

pub fn approve(
    journal: &mut impl Durable,
    effect: &str,
    grant: &Grant,
) -> Result<(), ReplicaError> {
    let scope = scope_of(grant.operation())?;
    let approval = match grant.lifetime() {
        Lifetime::Once => effect.to_owned(),
        Lifetime::Always => always_key(&scope),
    };
    orbist_fleet::approve(journal, &approval, &scope)?;
    let mut changes = vec![journal::delete(consent_key(effect))];
    let mut turn = next_turn(journal)?;
    for (task, waiting) in journal::entries_in::<(String, String)>(journal, WAITING)? {
        let (held_effect, held_scope) = waiting;
        let covered = grant.lifetime() == Lifetime::Always || held_effect == effect;
        if held_scope == scope && covered {
            let task = &task[WAITING.len()..];
            changes.push(journal::delete(journal::held_key(task)));
            changes.push(journal::delete(waiting_key(task)));
            changes.push(journal::delete(consent_key(&held_effect)));
            changes.push(journal::put(queued_key(&held_effect), &held_effect)?);
            changes.push(journal::put(turn_key(&held_effect), &turn)?);
            turn += 1;
        }
    }
    journal.record(&changes)
}

pub fn revoke_always(journal: &mut impl Durable, operation: &Operation) -> Result<(), OrderError> {
    let scope = scope_of(operation).map_err(ReplicaError::from)?;
    orbist_fleet::revoke(journal, &always_key(&scope))
}

pub fn withhold(
    journal: &mut impl Durable,
    effect: &str,
    outcome: Consent,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(consent_key(effect), &outcome)?])
}

const WAITING: &str = "waiting/";

fn waiting_key(task: &str) -> String {
    format!("{WAITING}{task}")
}

pub fn hold(
    journal: &mut impl Durable,
    task: &str,
    effect: &str,
    operation: &Operation,
    outcome: Consent,
) -> Result<(), ReplicaError> {
    journal.record(&[
        journal::put(waiting_key(task), &(effect, scope_of(operation)?))?,
        journal::delete(queued_key(effect)),
        journal::put(journal::held_key(task), &(task, outcome.to_string()))?,
    ])
}

pub fn held_reason(journal: &impl Durable, task: &str) -> Result<Option<String>, ReplicaError> {
    let held: Option<(String, String)> = journal::read(journal, &journal::held_key(task))?;
    match held {
        Some((_, reason)) => Ok(Some(reason)),
        None => Ok(journal::read(journal, &unknown_key(task))?),
    }
}

fn cleared(
    journal: &impl Durable,
    home: &impl Authority,
    request: &Request<'_>,
    executes: bool,
) -> Result<Cleared, Refused> {
    let peer = request.peer;
    if peer != home.identity() && home.confirms(peer).is_err() {
        return Err(Refused::Unverifiable);
    }
    if executes && request.operation.pin != peer.node_key.0 {
        return Err(Refused::Pin);
    }
    let ruling = ruling(journal, &request.operation.action)?;
    if ruling.permission == Permission::Deny {
        return Err(Refused::Denied);
    }
    if let Some(outcome) = journal::read(journal, &consent_key(request.effect))? {
        return Err(Refused::Consent(outcome));
    }
    if ruling.revision != request.operation.policy_revision {
        return Err(Refused::Stale);
    }
    let scope = scope_of(request.operation).map_err(ReplicaError::from)?;
    let now = request.now.max(home.now().0);
    let always = standing(journal, &always_key(&scope), &scope, now).is_ok();
    Ok(Cleared {
        needs_approval: ruling.permission == Permission::Ask && !always,
        scope,
        now,
    })
}

pub(super) fn queued_key(id: &str) -> String {
    format!("queued/{id}")
}

pub(super) fn turn_key(id: &str) -> String {
    format!("gate-turn/{id}")
}

fn turn(journal: &impl Durable, id: &str) -> Result<u64, ReplicaError> {
    Ok(journal::read(journal, &turn_key(id))?.unwrap_or_default())
}

fn next_turn(journal: &impl Durable) -> Result<u64, ReplicaError> {
    let taken: Vec<serde_json::Value> = journal::scan(journal, &turn_key(""))?;
    let highest = taken.iter().filter_map(serde_json::Value::as_u64).max();
    Ok(highest.unwrap_or_default() + 1)
}

pub fn queue(journal: &mut impl Durable, id: &str) -> Result<(), ReplicaError> {
    if effect(journal, id)?.is_some()
        || journal::read::<String>(journal, &queued_key(id))?.is_some()
    {
        return Ok(());
    }
    await_reconciliation(journal, id)
}

pub(super) fn await_reconciliation(
    journal: &mut impl Durable,
    id: &str,
) -> Result<(), ReplicaError> {
    let turn = next_turn(journal)?;
    journal.record(&[
        journal::put(queued_key(id), &id)?,
        journal::put(turn_key(id), &turn)?,
    ])
}

pub(super) fn settled(journal: &mut impl Durable, id: &str) -> Result<(), ReplicaError> {
    journal.record(&[
        journal::delete(queued_key(id)),
        journal::delete(turn_key(id)),
    ])
}

pub fn queued(journal: &impl Durable) -> Result<Vec<String>, ReplicaError> {
    let mut ordered = journal::scan::<String>(journal, "queued/")?
        .into_iter()
        .map(|id| Ok((turn(journal, &id)?, id)))
        .collect::<Result<Vec<_>, ReplicaError>>()?;
    ordered.sort();
    let mut queued: Vec<String> = ordered.into_iter().map(|(_, id)| id).collect();
    let held: Vec<(String, String)> = journal::scan(journal, "held/")?;
    queued.extend(held.into_iter().map(|(subject, _)| subject));
    Ok(queued)
}

fn trace_refusal(request: &Request<'_>, stage: &str, error: &Refused) {
    let reason = match error {
        Refused::Denied => "denied",
        Refused::Unverifiable => "unverifiable",
        Refused::Pin => "pin",
        Refused::Stale => "stale",
        Refused::Consent(_) => "consent",
        Refused::Custody(_) => "custody",
        Refused::Order(OrderError::Unknown) => "missing_approval",
        Refused::Order(OrderError::Revoked) => "revoked",
        Refused::Order(OrderError::Expired) => "expired",
        Refused::Order(OrderError::Spent) => "spent",
        Refused::Order(OrderError::OutOfScope) => "out_of_scope",
        Refused::Order(OrderError::Durability(_)) | Refused::Journal(_) => "journal",
        Refused::Effect(_) => "effect",
    };
    orbist_trace::event!("gate.refused", "task": request.operation.task, "stage": stage,
        "reason": reason, "consent": if let Refused::Consent(c) = error { Some(c) } else { None });
}

pub(super) fn check_disclosure(
    journal: &impl Durable,
    home: &impl Authority,
    request: &Request<'_>,
    sent: bool,
) -> Result<(), Refused> {
    orbist_trace::skip!("trace_refusal records denials with the send stage");
    disclosure(journal, home, request, sent).inspect_err(|error| {
        trace_refusal(
            request,
            if sent { "after_send" } else { "before_send" },
            error,
        );
    })
}

fn disclosure(
    journal: &impl Durable,
    home: &impl Authority,
    request: &Request<'_>,
    sent: bool,
) -> Result<(), Refused> {
    orbist_trace::skip!("check_disclosure records refusal without the data being disclosed");
    let clearance = cleared(journal, home, request, true)?;
    if clearance.needs_approval {
        let grant = standing(journal, request.effect, &clearance.scope, clearance.now)?;
        if grant.spent != sent {
            return Err(Refused::Denied);
        }
    }
    Ok(())
}

pub fn commit(
    journal: &mut impl Durable,
    home: &impl Authority,
    request: &Request<'_>,
) -> Result<Admission, Refused> {
    orbist_trace::skip!(
        "trace_refusal records admission failures and effects track successful execution"
    );
    admit(journal, home, request).inspect_err(|error| trace_refusal(request, "commit", error))
}

fn admit(
    journal: &mut impl Durable,
    home: &impl Authority,
    request: &Request<'_>,
) -> Result<Admission, Refused> {
    orbist_trace::skip!("commit records refusal without serializing the command or grant");
    let recorded = effect(journal, request.effect)?;
    let executes = recorded
        .as_ref()
        .is_none_or(|record| record.result.is_none());
    let cleared = cleared(journal, home, request, executes)?;
    let retry = recorded.as_ref().is_some_and(EffectRecord::awaits_retry);
    let mut alongside = Vec::new();
    if cleared.needs_approval {
        if retry {
            standing(journal, request.effect, &cleared.scope, cleared.now)?;
        } else {
            alongside.push(spending(
                journal,
                request.effect,
                &cleared.scope,
                cleared.now,
            )?);
        }
    }
    if recorded.is_none() {
        alongside.push(journal::delete(queued_key(request.effect)));
    }
    Ok(commit_intent(
        journal,
        request.effect,
        &cleared.scope,
        &alongside,
    )?)
}

struct Once<F>(Option<F>);

impl<F: FnOnce() -> String> ExternalService for Once<F> {
    fn invoke(&mut self, _effect: &str, _operation: &str) -> Option<String> {
        self.0.take().map(|action| action())
    }

    fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
        (EffectOutcome::Uncertain, None)
    }
}

pub fn perform(
    journal: &mut impl Durable,
    home: &impl Authority,
    request: &Request<'_>,
    action: impl FnOnce() -> String,
) -> Result<String, Refused> {
    match commit(journal, home, request)? {
        Admission::Invoke(committed) => Ok(invoke(journal, &mut Once(Some(action)), committed)?),
        Admission::Recorded(result) => Ok(result),
    }
}

pub fn redeem<'a>(
    journal: &impl Durable,
    request: &Request<'_>,
    custodian: &'a mut Custodian,
    home: &Coordinator,
    task: &str,
    handle: &Handle,
) -> Result<&'a SecretString, Refused> {
    orbist_trace::skip!("trace_refusal records failures without exposing credentials");
    redeem_secret(journal, request, custodian, home, task, handle)
        .inspect_err(|error| trace_refusal(request, "redeem", error))
}

fn redeem_secret<'a>(
    journal: &impl Durable,
    request: &Request<'_>,
    custodian: &'a mut Custodian,
    home: &Coordinator,
    task: &str,
    handle: &Handle,
) -> Result<&'a SecretString, Refused> {
    orbist_trace::skip!("The result and handle are private to the custodian");
    if request.peer != home.identity() {
        home.confirms(request.peer)
            .map_err(|refusal| match refusal {
                Refusal::ForeignTailnet => CustodyError::Tailnet,
                _ => CustodyError::Enrollment,
            })?;
    }
    let cleared = cleared(journal, home, request, true)?;
    if cleared.needs_approval {
        standing(journal, request.effect, &cleared.scope, cleared.now)?;
    }
    let now = Timestamp(cleared.now);
    if request.operation.task != task {
        return Err(CustodyError::Scope.into());
    }
    Ok(custodian.redeem(home, request.peer, handle, task, now)?)
}
