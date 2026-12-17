use redb::{ReadTransaction, ReadableTable, TableDefinition, WriteTransaction};
use serde::{Deserialize, Serialize};

use crate::StoreError;

const RECORDS: TableDefinition<(&str, &str), &[u8]> = TableDefinition::new("records");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Devices,
    Credentials,
    Attempts,
    Consensus,
    Log,
    Requests,
    Approvals,
    Effects,
    Checkpoints,
    Blobs,
    Moves,
    Ledger,
    Engine,
}

impl Scope {
    pub(crate) const ALL: [Self; 13] = [
        Self::Devices,
        Self::Credentials,
        Self::Attempts,
        Self::Consensus,
        Self::Log,
        Self::Requests,
        Self::Approvals,
        Self::Effects,
        Self::Checkpoints,
        Self::Blobs,
        Self::Moves,
        Self::Ledger,
        Self::Engine,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Devices => "devices",
            Self::Credentials => "credentials",
            Self::Attempts => "attempts",
            Self::Consensus => "consensus",
            Self::Log => "log",
            Self::Requests => "requests",
            Self::Approvals => "approvals",
            Self::Effects => "effects",
            Self::Checkpoints => "checkpoints",
            Self::Blobs => "blobs",
            Self::Moves => "moves",
            Self::Ledger => "ledger",
            Self::Engine => "engine",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub scope: Scope,
    pub key: String,
    pub updated_at: u64,
    pub value: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Put(Record),
    Delete { scope: Scope, key: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Export {
    pub schema: u64,
    pub records: Vec<Record>,
}

fn damaged(error: &serde_json::Error) -> StoreError {
    StoreError::Damaged(error.to_string())
}

pub(crate) fn apply(transaction: &WriteTransaction, changes: &[Change]) -> Result<(), StoreError> {
    let mut table = transaction
        .open_table(RECORDS)
        .map_err(StoreError::database)?;
    for change in changes {
        match change {
            Change::Put(record) => {
                let bytes = serde_json::to_vec(record).map_err(|error| damaged(&error))?;
                table
                    .insert((record.scope.name(), record.key.as_str()), bytes.as_slice())
                    .map_err(StoreError::database)?;
            }
            Change::Delete { scope, key } => {
                table
                    .remove((scope.name(), key.as_str()))
                    .map_err(StoreError::database)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn lookup(
    transaction: &ReadTransaction,
    scope: Scope,
    key: &str,
) -> Result<Option<Record>, StoreError> {
    orbist_trace::skip!(
        "lookup is a storage helper and its caller records the resulting transition"
    );
    let table = transaction
        .open_table(RECORDS)
        .map_err(StoreError::database)?;
    table
        .get((scope.name(), key))
        .map_err(StoreError::database)?
        .map(|value| serde_json::from_slice(value.value()).map_err(|error| damaged(&error)))
        .transpose()
}

pub(crate) fn read(transaction: &ReadTransaction, scope: Scope) -> Result<Vec<Record>, StoreError> {
    orbist_trace::skip!("read is a storage helper and its caller records the resulting transition");
    read_prefix(transaction, scope, "")
}

pub(crate) fn read_prefix(
    transaction: &ReadTransaction,
    scope: Scope,
    prefix: &str,
) -> Result<Vec<Record>, StoreError> {
    orbist_trace::skip!(
        "read_prefix is a storage helper and its caller records the resulting transition"
    );
    let table = transaction
        .open_table(RECORDS)
        .map_err(StoreError::database)?;
    let mut records = Vec::new();
    for entry in table
        .range((scope.name(), prefix)..)
        .map_err(StoreError::database)?
    {
        let (key, value) = entry.map_err(StoreError::database)?;
        let (entry_scope, entry_key) = key.value();
        if entry_scope != scope.name() || !entry_key.starts_with(prefix) {
            break;
        }
        records.push(serde_json::from_slice(value.value()).map_err(|error| damaged(&error))?);
    }
    Ok(records)
}
