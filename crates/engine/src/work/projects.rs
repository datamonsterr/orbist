use std::collections::{BTreeMap, BTreeSet};

use orbist_domain::{
    projects::{NavigationTarget, ProjectId},
    tasks::{AttemptId, AttemptRef, TaskId},
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{NodeKey, PROJECT_GRANTS, Refusal, TaskOrder};
use orbist_store::Change;
use serde::{Deserialize, Serialize};

use super::{instructions, intake};
use crate::{
    execution::{Blocked, check_destination},
    journal,
};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Project {
    id: u64,
    summary: Option<String>,
    blocked: Option<String>,
    revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brief {
    pub projects: Vec<(ProjectId, String)>,
    revisions: BTreeMap<u64, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Hold {
    #[error("a folder without Git runs only on its original computer")]
    LocalFolder,
    #[error("revoked")]
    Revoked,
    #[error("destination changed")]
    Retargeted,
    #[error("unsupported grants")]
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatched {
    Launched(TaskOrder),
    Held(Hold),
}

#[derive(Debug, Clone)]
pub struct Dispatch<'a> {
    pub principal: &'a str,
    pub project: ProjectId,
    pub task: TaskId,
    pub worker: &'a NodeKey,
}

fn key(project: ProjectId) -> String {
    format!("project/{:020}", project.0)
}

fn brief_key(principal: &str, workspace: &str) -> String {
    orbist_trace::skip!("Pure journal key derivation for workspace-scoped briefs");
    if workspace == "default" {
        format!("brief/{principal}")
    } else {
        format!("brief/{workspace}/{principal}")
    }
}

fn grant_prefix(subject: &str) -> String {
    format!("grant/{subject}/")
}

fn load(home: &Coordinator, project: ProjectId) -> Result<Project, ReplicaError> {
    Ok(journal::get(home, &key(project))?.unwrap_or(Project {
        id: project.0,
        ..Project::default()
    }))
}

fn change_project(
    home: &mut Coordinator,
    project: ProjectId,
    change: impl FnOnce(&mut Project),
) -> Result<(), Refusal> {
    let mut record = load(home, project).map_err(|_| Refusal::StorageUnavailable)?;
    change(&mut record);
    let change = journal::put(key(project), &record).map_err(|_| Refusal::StorageUnavailable)?;
    home.commit_with(None, &[change])
}

pub fn create_project(
    home: &mut Coordinator,
    project: ProjectId,
    summary: &str,
) -> Result<(), Refusal> {
    change_project(home, project, |record| {
        record.summary = Some(summary.to_owned());
    })
}

pub fn restrict_project(
    home: &mut Coordinator,
    project: ProjectId,
    reason: &str,
) -> Result<(), Refusal> {
    change_project(home, project, |record| {
        record.blocked = Some(reason.to_owned());
    })
}

pub fn project_enabled(home: &Coordinator, project: ProjectId) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only project enablement check");
    Ok(load(home, project)?.blocked.is_none())
}

pub fn retarget_project(home: &mut Coordinator, project: ProjectId) -> Result<(), Refusal> {
    change_project(home, project, |record| record.revision += 1)
}

pub fn grant(home: &mut Coordinator, subject: &str, capability: &str) -> Result<(), Refusal> {
    let key = format!("{}{capability}", grant_prefix(subject));
    let change = journal::put(key, &capability).map_err(|_| Refusal::StorageUnavailable)?;
    home.commit_with(None, &[change])
}

pub fn grants(home: &Coordinator, subject: &str) -> Result<Vec<String>, ReplicaError> {
    journal::list(home, &grant_prefix(subject))
}

pub fn allows(home: &Coordinator, subject: &str, action: &str) -> Result<bool, ReplicaError> {
    Ok(grants(home, subject)?
        .iter()
        .any(|grant| grant == action || grant.split('+').any(|part| part == action)))
}

pub fn revoke_grants(home: &mut Coordinator, subject: &str) -> Result<(), ReplicaError> {
    let revoked: Vec<Change> = journal::keys(home, &grant_prefix(subject))?
        .into_iter()
        .map(journal::delete)
        .collect();
    home.commit_with(None, &revoked)
        .map_err(|_| ReplicaError::Unreplicated)
}

pub fn assign_placed(
    home: &mut Coordinator,
    task: &TaskId,
    worker: &NodeKey,
    grants: Vec<String>,
    claimed: Vec<Change>,
) -> Result<TaskOrder, ReplicaError> {
    let attempt = AttemptRef {
        task_id: task.clone(),
        attempt_id: AttemptId("1".to_owned()),
    };
    let order = TaskOrder {
        attempt: attempt.clone(),
        target: NavigationTarget::Global,
        instructions: Vec::new(),
        grants,
    };
    let mut changes = intake::queued_task(home, task, order.target, "")?;
    changes.push(journal::put(format!("order/{}", task.0), &order)?);
    changes.extend(claimed);
    home.commit_with(Some((worker, attempt)), &changes)
        .map_err(|_| ReplicaError::Unreplicated)?;
    orbist_trace::event!(
        "task.assigned",
        "task": task.0,
        "worker": worker.0,
        "grants_count": order.grants.len(),
    );
    Ok(order)
}

pub fn brief(home: &mut Coordinator, principal: &str) -> Result<Brief, ReplicaError> {
    let workspace = super::active_workspace(home)?;
    let mut projects = Vec::new();
    for project in journal::list::<Project>(home, "project/")? {
        if super::project_workspace(home, ProjectId(project.id))? == workspace {
            projects.push(project);
        }
    }
    let brief = Brief {
        revisions: projects
            .iter()
            .map(|project| (project.id, project.revision))
            .collect(),
        projects: projects
            .into_iter()
            .filter(|project| project.blocked.is_none())
            .filter_map(|project| Some((ProjectId(project.id), project.summary?)))
            .collect(),
    };
    let change = journal::put(brief_key(principal, &workspace), &brief)?;
    home.commit_with(None, &[change])
        .map_err(|_| ReplicaError::Unreplicated)?;
    orbist_trace::event!("project.brief_created", "workspace": workspace, "projects": brief.projects.len());
    Ok(brief)
}

pub fn last_brief(home: &Coordinator, principal: &str) -> Result<Option<Brief>, ReplicaError> {
    orbist_trace::skip!("Read-only lookup of the active workspace brief");
    let workspace = super::active_workspace(home)?;
    journal::get(home, &brief_key(principal, &workspace))
}

fn hold_reason(
    home: &Coordinator,
    dispatch: &Dispatch<'_>,
    capabilities: &BTreeSet<String>,
) -> Result<Option<Hold>, ReplicaError> {
    orbist_trace::skip!("Read-only hold reason computation for dispatch");
    let project = load(home, dispatch.project)?;
    let briefed = last_brief(home, dispatch.principal)?.map(|brief| {
        brief
            .revisions
            .get(&dispatch.project.0)
            .copied()
            .unwrap_or_default()
    });
    Ok(
        if super::registry::folder_elsewhere(home, dispatch.project, dispatch.worker)? {
            Some(Hold::LocalFolder)
        } else if project.blocked.is_some() {
            Some(Hold::Revoked)
        } else if briefed.is_some_and(|revision| revision != project.revision) {
            Some(Hold::Retargeted)
        } else if capabilities.contains(PROJECT_GRANTS) {
            None
        } else {
            Some(Hold::Unsupported)
        },
    )
}

pub fn dispatch_task(
    home: &mut Coordinator,
    dispatch: &Dispatch<'_>,
) -> Result<Dispatched, ReplicaError> {
    let target = NavigationTarget::Project(dispatch.project);
    let capabilities = home.capabilities(dispatch.worker);
    let held = hold_reason(home, dispatch, &capabilities)?;
    let mut changes: Vec<Change> = intake::queued_task(home, &dispatch.task, target, "")?;
    let attempt = AttemptRef {
        task_id: dispatch.task.clone(),
        attempt_id: AttemptId("1".to_owned()),
    };
    let Some(reason) = held else {
        let order = TaskOrder {
            attempt: attempt.clone(),
            target,
            instructions: instructions(home, target)?,
            grants: grants(home, &target.conversation().0)?,
        };
        changes.push(journal::put(format!("order/{}", dispatch.task.0), &order)?);
        home.commit_with(Some((dispatch.worker, attempt)), &changes)
            .map_err(|_| ReplicaError::Unreplicated)?;
        orbist_trace::event!(
            "task.dispatched",
            "task": dispatch.task.0,
            "project": dispatch.project.0,
            "worker": dispatch.worker.0,
            "outcome": "launched",
        );
        return Ok(Dispatched::Launched(order));
    };
    changes.push(journal::put(
        journal::held_key(&dispatch.task.0),
        &(&dispatch.task.0, reason.to_string()),
    )?);
    home.commit_with(None, &changes)
        .map_err(|_| ReplicaError::Unreplicated)?;
    orbist_trace::event!(
        "task.dispatched",
        "task": dispatch.task.0,
        "project": dispatch.project.0,
        "worker": dispatch.worker.0,
        "outcome": "held",
        "reason": reason.to_string(),
    );
    Ok(Dispatched::Held(reason))
}

pub fn start_task(
    home: &mut Coordinator,
    task: &TaskId,
    worker: &NodeKey,
) -> Result<(), ReplicaError> {
    let changes = intake::queued_task(home, task, NavigationTarget::Global, "")?;
    let attempt = AttemptRef {
        task_id: task.clone(),
        attempt_id: AttemptId("1".to_owned()),
    };
    home.commit_with(Some((worker, attempt)), &changes)
        .map_err(|error| match error {
            Refusal::StaleGeneration => ReplicaError::NotLeader,
            _ => ReplicaError::Unreplicated,
        })?;
    orbist_trace::event!(
        "task.delegated",
        "task": task.0,
        "worker": worker.0,
        "kind": "start",
    );
    Ok(())
}

pub fn move_task(home: &mut Coordinator, task: &TaskId, worker: &NodeKey) -> Result<(), Blocked> {
    if let Some(project) = task_project(home, task)?
        && super::local_folder(home, project)?
    {
        return Err(Refusal::OutOfScope.into());
    }
    let (prior, latest) = home
        .assignments()
        .filter(|(attempt, _)| attempt.task_id == *task)
        .fold((None, 0), |(live, latest), (attempt, assignment)| {
            let number = attempt.attempt_id.0.parse().unwrap_or(0);
            let live = if assignment.state.is_final() {
                live
            } else {
                Some(attempt.clone())
            };
            (live, latest.max(number))
        });
    let next = AttemptRef {
        task_id: task.clone(),
        attempt_id: AttemptId((latest + 1_u64).to_string()),
    };
    let prior = prior.ok_or(Refusal::OutOfScope)?;
    check_destination(home, worker)?;
    home.supersede(&prior, worker, next, &[])?;
    orbist_trace::event!(
        "task.delegated",
        "task": task.0,
        "worker": worker.0,
        "kind": "move",
        "attempt": latest + 1,
    );
    Ok(())
}

fn task_project(home: &Coordinator, task: &TaskId) -> Result<Option<ProjectId>, ReplicaError> {
    let order: Option<TaskOrder> = journal::get(home, &format!("order/{}", task.0))?;
    Ok(match order.map(|order| order.target) {
        Some(NavigationTarget::Project(project)) => Some(project),
        _ => None,
    })
}

pub fn remember_decision(
    home: &mut Coordinator,
    task: &TaskId,
    decision: &str,
) -> Result<(), super::MemoryError> {
    let project = task_project(home, task)?.ok_or(Refusal::OutOfScope)?;
    super::remember(home, project, decision, "decision")
}

pub fn task_summary(home: &Coordinator, task: &TaskId) -> Result<Option<String>, ReplicaError> {
    let Some(project) = task_project(home, task)? else {
        return Ok(None);
    };
    Ok(load(home, project)?.summary)
}
