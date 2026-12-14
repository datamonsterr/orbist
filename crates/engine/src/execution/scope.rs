use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleBinding {
    pub driver: String,
    pub account: String,
    pub model: String,
}

pub fn bind_role(
    journal: &mut impl Durable,
    role: &str,
    binding: &RoleBinding,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("role/{role}"), binding)?])
}

pub fn role_binding(
    journal: &impl Durable,
    role: &str,
) -> Result<Option<RoleBinding>, ReplicaError> {
    journal::read(journal, &format!("role/{role}"))
}

pub fn set_use_on(
    journal: &mut impl Durable,
    account: &str,
    projects: &[&str],
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("use-on/{account}"), &projects)?])
}

pub fn set_task_project(
    journal: &mut impl Durable,
    task: &str,
    project: &str,
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("task-project/{task}"), &project)?])
}

pub fn in_scope(journal: &impl Durable, account: &str, task: &str) -> Result<bool, ReplicaError> {
    let allowed: Option<Vec<String>> = journal::read(journal, &format!("use-on/{account}"))?;
    let Some(allowed) = allowed else {
        return Ok(true);
    };
    let project: Option<String> = journal::read(journal, &format!("task-project/{task}"))?;
    Ok(project.is_some_and(|project| allowed.contains(&project)))
}

pub fn list_account_models(
    journal: &mut impl Durable,
    account: &str,
    models: &[&str],
) -> Result<(), ReplicaError> {
    journal.record(&[journal::put(format!("account-models/{account}"), &models)?])
}

pub fn account_models(
    journal: &impl Durable,
    account: &str,
) -> Result<Option<Vec<String>>, ReplicaError> {
    journal::read(journal, &format!("account-models/{account}"))
}
