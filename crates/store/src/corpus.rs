use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{Lease, StoreError, acquire, migration, remove_if_present, sibling};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventKind {
    Dispatch,
    Supervision,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticEvent {
    pub version: u64,
    pub kind: EventKind,
    pub id: u64,
    pub at: u64,
}

pub struct Corpus {
    staging: PathBuf,
    destination: PathBuf,
    _lease: Lease,
}

fn encode(input: &Value, version: u64) -> Result<Vec<u8>, StoreError> {
    let events = Vec::<DiagnosticEvent>::deserialize(input)
        .map_err(|_| StoreError::Damaged("invalid diagnostic events".into()))?;
    let mut hash = Sha256::new();
    hash.update(version.to_be_bytes());
    hash.update(input.to_string());
    Ok(
        json!({"version":version,"provenance":hash.finalize().as_slice(),"events":events})
            .to_string()
            .into_bytes(),
    )
}

impl Corpus {
    pub fn stage(destination: &Path, input: &Value, version: u64) -> Result<Self, StoreError> {
        let bytes = encode(input, version)?;
        let lease = acquire(&sibling(destination, "lock"))?;
        let staging = sibling(destination, "pending");
        remove_if_present(&staging)?;
        File::create_new(&staging)?.write_all(&bytes)?;
        Ok(Self {
            staging,
            destination: destination.to_owned(),
            _lease: lease,
        })
    }

    pub fn publish(self) -> Result<(), StoreError> {
        migration::publish(&self.staging, &self.destination)
    }

    pub fn matches(path: &Path, input: &Value, version: u64) -> Result<bool, StoreError> {
        Ok(fs::read(path)? == encode(input, version)?)
    }
}
