use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Permission;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    pub actor: String,
    pub project: String,
    pub task: String,
    pub attempt: String,
    pub step: String,
    pub pin: String,
    pub selection: String,
    pub action: String,
    pub command_revision: u64,
    pub inputs: BTreeMap<String, String>,
    pub data_version: String,
    pub scope: String,
    pub destination: String,
    pub policy_revision: u64,
    pub config_revision: u64,
    pub secrets: BTreeMap<String, u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lifetime {
    Once,
    Always,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    operation: Operation,
    lifetime: Lifetime,
}

impl Grant {
    #[must_use]
    pub fn operation(&self) -> &Operation {
        &self.operation
    }

    #[must_use]
    pub fn lifetime(&self) -> Lifetime {
        self.lifetime
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    operation: Operation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outdated;

impl Review {
    #[must_use]
    pub fn of(operation: Operation) -> Self {
        Self { operation }
    }

    pub fn approve(self, current: &Operation, lifetime: Lifetime) -> Result<Grant, Outdated> {
        if self.operation == *current {
            Ok(Grant {
                operation: self.operation,
                lifetime,
            })
        } else {
            Err(Outdated)
        }
    }
}

#[must_use]
pub fn decide(permission: Permission, grant: Option<&Grant>, operation: &Operation) -> Permission {
    match (permission, grant) {
        (Permission::Ask, Some(grant)) if grant.operation == *operation => Permission::Allow,
        _ => permission,
    }
}
