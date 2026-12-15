use orbist_fleet::{Coordinator, ReplicaError};
use serde::{Deserialize, Serialize};

use crate::journal;

const TARGET: &str = "cleanup/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub machine: String,
    pub file: String,
}

fn key(target: &Target) -> String {
    format!("{TARGET}{}/{}", target.machine, target.file)
}

pub fn confirm_cleanup(home: &mut Coordinator, targets: &[Target]) -> Result<(), ReplicaError> {
    let changes = targets
        .iter()
        .map(|target| journal::put(key(target), target))
        .collect::<Result<Vec<_>, _>>()?;
    home.commit_with(None, &changes)
        .map_err(|_| ReplicaError::Unreplicated)
}

pub fn pending_cleanup(home: &Coordinator) -> Result<Vec<Target>, ReplicaError> {
    journal::list(home, TARGET)
}

pub fn settle_cleanup(home: &mut Coordinator, target: &Target) -> Result<(), ReplicaError> {
    home.commit_with(None, &[journal::delete(key(target))])
        .map_err(|_| ReplicaError::Unreplicated)
}
