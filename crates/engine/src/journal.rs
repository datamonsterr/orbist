use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_store::{Change, Record, Scope};
use serde::{Serialize, de::DeserializeOwned};

pub(crate) fn put<V: Serialize>(key: String, value: &V) -> Result<Change, ReplicaError> {
    Ok(Change::Put(Record {
        scope: Scope::Engine,
        key,
        updated_at: 0,
        value: serde_json::to_value(value)?,
    }))
}

pub(crate) fn delete(key: String) -> Change {
    Change::Delete {
        scope: Scope::Engine,
        key,
    }
}

pub(crate) fn get<V: DeserializeOwned>(
    home: &Coordinator,
    key: &str,
) -> Result<Option<V>, ReplicaError> {
    home.records(Scope::Engine)?
        .into_iter()
        .find(|record| record.key == key)
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .transpose()
}

pub(crate) fn list<V: DeserializeOwned>(
    home: &Coordinator,
    prefix: &str,
) -> Result<Vec<V>, ReplicaError> {
    let mut records: Vec<Record> = home
        .records(Scope::Engine)?
        .into_iter()
        .filter(|record| record.key.starts_with(prefix))
        .collect();
    records.sort_by(|left, right| left.key.cmp(&right.key));
    records
        .into_iter()
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .collect()
}

pub(crate) fn entries<V: DeserializeOwned>(
    home: &Coordinator,
    prefix: &str,
) -> Result<Vec<(String, V)>, ReplicaError> {
    home.records(Scope::Engine)?
        .into_iter()
        .filter(|record| record.key.starts_with(prefix))
        .map(|record| Ok((record.key, serde_json::from_value(record.value)?)))
        .collect()
}

pub(crate) fn keys(home: &Coordinator, prefix: &str) -> Result<Vec<String>, ReplicaError> {
    Ok(home
        .records(Scope::Engine)?
        .into_iter()
        .map(|record| record.key)
        .filter(|key| key.starts_with(prefix))
        .collect())
}

pub(crate) fn read<V: DeserializeOwned>(
    journal: &impl Durable,
    key: &str,
) -> Result<Option<V>, ReplicaError> {
    journal
        .records(Scope::Engine)?
        .into_iter()
        .find(|record| record.key == key)
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .transpose()
}

pub(crate) fn scan<V: DeserializeOwned>(
    journal: &impl Durable,
    prefix: &str,
) -> Result<Vec<V>, ReplicaError> {
    journal
        .records(Scope::Engine)?
        .into_iter()
        .filter(|record| record.key.starts_with(prefix))
        .map(|record| serde_json::from_value(record.value).map_err(Into::into))
        .collect()
}

pub(crate) fn held_key(subject: &str) -> String {
    format!("held/{subject}")
}

pub(crate) fn entries_in<V: DeserializeOwned>(
    journal: &impl Durable,
    prefix: &str,
) -> Result<Vec<(String, V)>, ReplicaError> {
    journal
        .records(Scope::Engine)?
        .into_iter()
        .filter(|record| record.key.starts_with(prefix))
        .map(|record| Ok((record.key, serde_json::from_value(record.value)?)))
        .collect()
}
