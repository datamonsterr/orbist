use std::collections::{BTreeMap, BTreeSet};

use orbist_domain::tasks::AttemptRef;
use orbist_protocol::{NodeKey, Role, Timestamp};
use orbist_store::{Change, Record, Scope, StoreError};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use crate::{Assignment, Durable, ReplicaError};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct OfferRecord {
    pub offer_id: [u8; 32],
    pub secret_digest: [u8; 32],
    pub device_name: String,
    pub role: Role,
    pub expires_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<NodeKey>,
    pub used_by: Option<NodeKey>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Member {
    pub device_key: [u8; 32],
    pub role: Role,
    pub revoked: bool,
    pub last_seen: Timestamp,
    pub free_slots: u32,
    pub running: Vec<AttemptRef>,
    #[serde(default)]
    pub capabilities: BTreeSet<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub route: String,
}

#[derive(Serialize, Deserialize)]
struct Keyed<K, V> {
    id: K,
    value: V,
}

pub(crate) fn digest(secret: &[u8; 32]) -> [u8; 32] {
    Sha256::digest(secret).into()
}

impl OfferRecord {
    pub(crate) fn change(&self, now: Timestamp) -> Result<Change, StoreError> {
        put(Scope::Credentials, &self.offer_id, self, now)
    }
}

impl Member {
    pub(crate) fn change(&self, node: &NodeKey, now: Timestamp) -> Result<Change, StoreError> {
        put(Scope::Devices, node, self, now)
    }
}

pub(crate) fn unbinding(attempt: &AttemptRef) -> Result<Change, StoreError> {
    let key =
        serde_json::to_string(attempt).map_err(|error| StoreError::Damaged(error.to_string()))?;
    Ok(Change::Delete {
        scope: Scope::Attempts,
        key,
    })
}

pub(crate) fn binding(
    attempt: &AttemptRef,
    assignment: &Assignment,
    now: Timestamp,
) -> Result<Change, StoreError> {
    put(Scope::Attempts, attempt, assignment, now)
}

fn put<K: Serialize, V: Serialize>(
    scope: Scope,
    id: &K,
    value: &V,
    now: Timestamp,
) -> Result<Change, StoreError> {
    let damaged = |error: serde_json::Error| StoreError::Damaged(error.to_string());
    Ok(Change::Put(Record {
        scope,
        key: serde_json::to_string(id).map_err(damaged)?,
        updated_at: now.0,
        value: serde_json::to_value(Keyed { id, value }).map_err(damaged)?,
    }))
}

fn load<K, V>(store: &impl Durable, scope: Scope) -> Result<BTreeMap<K, V>, ReplicaError>
where
    K: DeserializeOwned + Ord,
    V: DeserializeOwned,
{
    store
        .records(scope)?
        .into_iter()
        .map(|record| {
            serde_json::from_value::<Keyed<K, V>>(record.value)
                .map(|keyed| (keyed.id, keyed.value))
                .map_err(ReplicaError::from)
        })
        .collect()
}

pub(crate) fn offers(
    store: &impl Durable,
) -> Result<BTreeMap<[u8; 32], OfferRecord>, ReplicaError> {
    load(store, Scope::Credentials)
}

pub(crate) fn members(store: &impl Durable) -> Result<BTreeMap<NodeKey, Member>, ReplicaError> {
    load(store, Scope::Devices)
}

pub(crate) fn assignments(
    store: &impl Durable,
) -> Result<BTreeMap<AttemptRef, Assignment>, ReplicaError> {
    load(store, Scope::Attempts)
}
