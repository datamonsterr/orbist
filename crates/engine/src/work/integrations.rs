use std::collections::BTreeSet;

use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::Refusal;
use serde::{Deserialize, Serialize};

use crate::{
    execution::{
        Admission, EffectError, ExternalService, Refused, Request, Scrubber, commit, invoke,
        record_usage,
    },
    journal,
};

const PREFIX: &str = "integration/";

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Integration {
    pub name: String,
    pub external: bool,
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Configured {
    pub integration: Integration,
    pub enabled: bool,
    pub disabled_actions: BTreeSet<String>,
    #[serde(default)]
    pub ask: std::collections::BTreeMap<String, bool>,
}

impl Configured {
    fn offers(&self, action: &str) -> bool {
        self.enabled
            && !self.disabled_actions.contains(action)
            && self.integration.actions.iter().any(|known| known == action)
    }
}

pub trait Reachable {
    fn reachable(&self) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Health {
    Ready,
    Unreachable,
    Disabled,
}

#[derive(Debug, thiserror::Error)]
pub enum IntegrationError {
    #[error("the integration or tool is disabled or unknown")]
    Disabled,
    #[error("the integration cannot be reached")]
    Unreachable,
    #[error(transparent)]
    Gate(#[from] Refused),
    #[error(transparent)]
    Effect(#[from] EffectError),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn key(name: &str) -> String {
    format!("{PREFIX}{name}")
}

fn configured(home: &Coordinator, name: &str) -> Result<Configured, IntegrationError> {
    journal::get(home, &key(name))?.ok_or(IntegrationError::Disabled)
}

fn store(home: &mut Coordinator, configured: &Configured) -> Result<(), IntegrationError> {
    let change = journal::put(key(&configured.integration.name), configured)?;
    Ok(home.commit_with(None, &[change])?)
}

pub fn configure_integration(
    home: &mut Coordinator,
    integration: &Integration,
) -> Result<(), IntegrationError> {
    orbist_trace::event!("integration.configured", "actions": integration.actions.len());
    let configured = Configured {
        ask: std::collections::BTreeMap::new(),
        integration: integration.clone(),
        enabled: true,
        disabled_actions: BTreeSet::new(),
    };
    store(home, &configured)
}

pub fn set_integration_policy(
    home: &mut Coordinator,
    name: &str,
    action: &str,
    ask: bool,
) -> Result<(), IntegrationError> {
    let mut current = configured(home, name)?;
    if !current
        .integration
        .actions
        .iter()
        .any(|known| known == action)
    {
        return Err(IntegrationError::Disabled);
    }
    current.ask.insert(action.to_owned(), ask);
    store(home, &current)?;
    orbist_trace::event!("integration.policy", "ask": ask);
    Ok(())
}

pub fn enable_integration(
    home: &mut Coordinator,
    name: &str,
    enabled: bool,
) -> Result<(), IntegrationError> {
    let current = configured(home, name)?;
    store(home, &Configured { enabled, ..current })
}

pub fn enable_action(
    home: &mut Coordinator,
    name: &str,
    action: &str,
    enabled: bool,
) -> Result<(), IntegrationError> {
    let mut current = configured(home, name)?;
    if enabled {
        current.disabled_actions.remove(action);
    } else {
        current.disabled_actions.insert(action.to_owned());
    }
    store(home, &current)
}

pub(super) fn offers(home: &Coordinator, name: &str, action: &str) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only check of whether an integration offers an action");
    Ok(journal::get::<Configured>(home, &key(name))?
        .is_some_and(|configured| configured.offers(action)))
}

pub fn integration_actions(home: &Coordinator) -> Result<Vec<String>, ReplicaError> {
    let mut actions: Vec<String> = journal::list::<Configured>(home, PREFIX)?
        .iter()
        .flat_map(|known| {
            let name = &known.integration.name;
            known
                .integration
                .actions
                .iter()
                .filter(|action| known.offers(action))
                .map(move |action| format!("{name}.{action}"))
        })
        .collect();
    actions.sort();
    Ok(actions)
}

pub fn integration_health(
    home: &Coordinator,
    name: &str,
    service: &impl Reachable,
) -> Result<Health, IntegrationError> {
    Ok(if !configured(home, name)?.enabled {
        Health::Disabled
    } else if service.reachable() {
        Health::Ready
    } else {
        Health::Unreachable
    })
}

const STATUS: &str = "integration-health/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationStatus {
    pub name: String,
    pub health: Health,
    pub at: u64,
}

pub fn record_integration_check(
    home: &mut Coordinator,
    name: &str,
    service: &impl Reachable,
    account: Option<String>,
    at: u64,
) -> Result<(), IntegrationError> {
    let health = integration_health(home, name, service)?;
    let mut current = configured(home, name)?;
    if health == Health::Ready {
        current.integration.account = account;
    }
    let status = IntegrationStatus {
        name: name.to_owned(),
        health,
        at,
    };
    home.commit_with(
        None,
        &[
            journal::put(key(name), &current)?,
            journal::put(format!("{STATUS}{name}"), &status)?,
        ],
    )?;
    orbist_trace::event!("integration.checked","healthy":health==Health::Ready);
    Ok(())
}

pub fn probe_integrations(
    home: &mut Coordinator,
    reachable: &impl Fn(&str) -> bool,
    now: u64,
) -> Result<(), IntegrationError> {
    let changes = journal::list::<Configured>(home, PREFIX)?
        .into_iter()
        .map(|configured| {
            let name = configured.integration.name;
            let health = if !configured.enabled {
                Health::Disabled
            } else if reachable(&name) {
                Health::Ready
            } else {
                Health::Unreachable
            };
            let status = IntegrationStatus {
                name,
                health,
                at: now,
            };
            journal::put(format!("{STATUS}{}", status.name), &status)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(home.commit_with(None, &changes)?)
}

pub fn integration_statuses(home: &Coordinator) -> Result<Vec<IntegrationStatus>, ReplicaError> {
    journal::list(home, STATUS)
}

pub fn invoke_integration(
    home: &Coordinator,
    journal: &mut impl Durable,
    scrubber: &Scrubber,
    service: &mut (impl ExternalService + Reachable),
    request: &Request<'_>,
) -> Result<String, IntegrationError> {
    let (name, action) = request
        .operation
        .action
        .split_once('.')
        .ok_or(IntegrationError::Disabled)?;
    orbist_trace::skip!("The execution gate records invocation outcomes without credentials");
    let current = configured(home, name)?;
    if !current.offers(action) {
        return Err(IntegrationError::Disabled);
    }
    if current.ask.get(action) == Some(&true) {
        let scope = crate::execution::scope_of(request.operation).map_err(ReplicaError::from)?;
        if !matches!(orbist_fleet::standing(journal, request.effect, &scope, request.now), Ok(grant) if !grant.spent)
        {
            return Err(Refused::Denied.into());
        }
    }
    if !service.reachable() {
        return Err(IntegrationError::Unreachable);
    }
    let result = match commit(journal, home, request)? {
        Admission::Invoke(committed) => invoke(journal, service, committed)?,
        Admission::Recorded(result) => result,
    };
    record_usage(journal, name, request.effect, Some(1))?;
    let masked = scrubber.text(&result);
    Ok(masked.value().as_str().unwrap_or_default().to_owned())
}
