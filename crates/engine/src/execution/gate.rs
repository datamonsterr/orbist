use orbist_fleet::{
    Admission, Durable, EffectError, OrderError, ReplicaError, commit_intent, effect, spending,
    standing,
};
use orbist_policy::{Operation, Permission};

#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub effect: &'a str,
    pub scope: &'a str,
    pub permission: Permission,
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("policy denies this operation")]
    Denied,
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

pub fn approve(journal: &mut impl Durable, effect: &str, scope: &str) -> Result<(), ReplicaError> {
    orbist_fleet::approve(journal, effect, scope)
}

pub fn commit(journal: &mut impl Durable, request: &Request<'_>) -> Result<Admission, Refused> {
    let alongside = match request.permission {
        Permission::Deny => return Err(Refused::Denied),
        Permission::Allow => None,
        Permission::Ask => {
            if effect(journal, request.effect)?.is_some_and(|record| record.awaits_retry()) {
                standing(journal, request.effect, request.scope)?;
                None
            } else {
                Some(spending(journal, request.effect, request.scope)?)
            }
        }
    };
    Ok(commit_intent(
        journal,
        request.effect,
        request.scope,
        alongside.as_slice(),
    )?)
}
