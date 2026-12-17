pub mod live;
use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_policy::Operation;
use orbist_protocol::Refusal;
use serde::{Deserialize, Serialize};

use super::{
    adapters::{Authentication, SignInError},
    effects::{Admission, EffectError, ExternalService, effect, invoke, reconcile},
    gate::{self, Refused, Request},
    scrub::Scrubber,
};
use crate::{
    journal,
    work::{self, DeliveryError},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForgeMethod {
    Browser,
    Cli,
    Key,
}

pub trait ForgeHost {
    fn authenticate(&mut self, method: ForgeMethod) -> Authentication;
}

#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    #[error("wrong pin")]
    WrongPin,
    #[error("foreign tailnet")]
    ForeignTailnet,
    #[error("no forge identity is connected for this delivery")]
    Unidentified,
    #[error("delivery waits for a grant")]
    Ungranted,
    #[error("delivery waits for its checks and reviews")]
    Unready,
    #[error("the delivery outcome is uncertain and held for reconciliation")]
    Held,
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

const IDENTITY: &str = "forge/identity";

pub fn connect_forge(
    journal: &mut impl Durable,
    host: &mut impl ForgeHost,
    scrubber: &Scrubber,
    method: ForgeMethod,
) -> Result<String, SignInError> {
    let identity = match host.authenticate(method) {
        Authentication::Identity(identity) => identity,
        Authentication::Cancelled => return Err(SignInError::Cancelled),
        Authentication::Failed(reason) => {
            return Err(SignInError::Failed(scrubber.text(&reason)));
        }
    };
    orbist_trace::event!("forge.connected","method":method);
    journal.record(&[
        journal::put(IDENTITY.to_owned(), &identity)?,
        journal::put("forge/method".into(), &method)?,
    ])?;
    Ok(identity)
}

pub fn revoke_forge(journal: &mut impl Durable) -> Result<(), ReplicaError> {
    journal.record(&[journal::delete(IDENTITY.to_owned())])
}

pub fn forge_identity(journal: &impl Durable) -> Result<Option<String>, ReplicaError> {
    journal::read(journal, IDENTITY)
}

pub fn publish(
    journal: &mut impl Durable,
    home: &Coordinator,
    forge: &mut impl ExternalService,
    request: &Request<'_>,
) -> Result<String, ForgeError> {
    if request.peer != home.identity() {
        home.confirms(request.peer)
            .map_err(|refusal| match refusal {
                Refusal::ForeignTailnet => ForgeError::ForeignTailnet,
                _ => ForgeError::WrongPin,
            })?;
    }
    let recorded = effect(journal, request.effect)?;
    if let Some(result) = recorded.as_ref().and_then(|record| record.result.clone()) {
        return Ok(result);
    }
    if forge_identity(journal)?.as_ref() != Some(&request.operation.selection) {
        return Err(ForgeError::Unidentified);
    }
    let operation = request.operation;
    let waiting = format!("{}:{}", operation.action, operation.data_version);
    if !work::allows(home, &operation.project, &operation.action)? {
        gate::queue(journal, &waiting)?;
        return Err(ForgeError::Ungranted);
    }
    if operation.action == "merge" && !ready(home, operation)? {
        gate::queue(journal, &waiting)?;
        return Err(ForgeError::Unready);
    }
    if recorded.is_some_and(|record| !record.awaits_retry()) {
        match reconcile(journal, forge, request.effect) {
            Ok(()) => {}
            Err(error) => return hold_delivery(journal, request.effect, error),
        }
    }
    let result = match gate::commit(journal, home, request)? {
        Admission::Recorded(result) => result,
        Admission::Invoke(committed) => match invoke(journal, forge, committed) {
            Ok(result) => result,
            Err(error) => return hold_delivery(journal, request.effect, error),
        },
    };
    gate::settled(journal, request.effect)?;
    gate::settled(journal, &waiting)?;
    Ok(result)
}

fn ready(home: &Coordinator, operation: &Operation) -> Result<bool, ForgeError> {
    let task = TaskId(operation.task.clone());
    match work::head(home, &task).and_then(|head| match head {
        None => Ok(true),
        Some(_) => Ok(work::mergeable(home, &task)? == operation.data_version),
    }) {
        Ok(ready) => Ok(ready),
        Err(DeliveryError::Waiting(_)) => Ok(false),
        Err(_) => Err(ReplicaError::Unreplicated.into()),
    }
}

fn hold_delivery(
    journal: &mut impl Durable,
    id: &str,
    error: EffectError,
) -> Result<String, ForgeError> {
    if let EffectError::Journal(error) = error {
        return Err(error.into());
    }
    gate::await_reconciliation(journal, id)?;
    Err(ForgeError::Held)
}

pub fn method(home: &Coordinator) -> Result<Option<ForgeMethod>, ReplicaError> {
    orbist_trace::skip!("Credential source lookup contains no credentials");
    journal::get(home, "forge/method")
}
