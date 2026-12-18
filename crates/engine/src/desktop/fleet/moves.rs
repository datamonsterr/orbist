use super::{
    AttemptRef, Coordinator, NavigationTarget, NodeKey, ProjectId, ReplicaError, RunState, TaskId,
    attempts, children, fleet, follow_ups, lease_holders, next_attempt, project_folder, task_order,
    text, work, worker_candidate, workers,
};
use crate::desktop::{login_mode, runs, task_of};
use orbist_fleet::transfer::{Move, Stage};
use orbist_remote::handoff::{generate_handoff_id, sha256_hex};

fn revision(home: &Coordinator, task: &TaskId, project: ProjectId) -> Result<String, ReplicaError> {
    orbist_trace::skip!("Hashes instruction state without recording message contents");
    let target = NavigationTarget::Project(project);
    Ok(sha256_hex(&serde_json::to_vec(&(
        work::generation(home, task)?,
        work::pending(home, task)?,
        work::instructions(home, target)?,
        work::history(home, target)?.len(),
        follow_ups(home, &task.0)?,
    ))?))
}

fn plan(
    home: &mut Coordinator,
    source: &AttemptRef,
    target: &NodeKey,
    id: &str,
    now: u64,
) -> Result<Move, String> {
    orbist_trace::skip!("Read-only move preflight. Move::save records the accepted proposal");
    home.check_caller(&source.task_id.0).map_err(text)?;
    let task = task_of(home, &source.task_id.0)
        .map_err(text)?
        .ok_or("Unknown task.")?;
    let NavigationTarget::Project(project) = task.target else {
        return Err("Only Git project tasks can move.".into());
    };
    if work::local_folder(home, project).map_err(text)?
        || !work::project_enabled(home, project).map_err(text)?
    {
        return Err("Moves require an approved Git project. Folder-only work stays local.".into());
    }
    let prior = attempts(home)
        .map_err(text)?
        .into_iter()
        .find(|a| a.id == *source && a.movable && a.project == project.0 && a.worker != *target)
        .ok_or("Choose another worker after this turn and all child work have settled.")?;
    let family = children(home, &task.id.0).map_err(text)?;
    if runs(home).map_err(text)?.iter().any(|run| {
        family.contains(&run.task) && !matches!(run.state, RunState::Done | RunState::Failed)
    }) {
        return Err("Wait for this task and its children to settle.".into());
    }
    let worker = workers(home, now)
        .map_err(text)?
        .into_iter()
        .find(|w| &w.id == target)
        .ok_or("Reconnect the destination and approve project setup there.")?;
    if let Some(reason) = worker.reason {
        return Err(reason);
    }
    let folder = project_folder(home, project)
        .map_err(text)?
        .ok_or("Missing project folder.")?;
    let repo = work::repository_identity(&folder).map_err(text)?;
    let original = home
        .assignment(source)
        .and_then(|a| a.execution.as_ref())
        .ok_or("Missing source execution.")?;
    if original.order.profile.repository != repo {
        return Err("The source repository changed.".into());
    }
    let mode = login_mode(home, &task.target.conversation().0).map_err(text)?;
    let holders = lease_holders(home).map_err(text)?;
    let policy =
        super::execution::limits::policy(&super::Journal(home), &task.id.0).map_err(text)?;
    let profile = worker_candidate(home, &worker, project, &repo, &mode)
        .map_err(text)?
        .ok_or("Approve this Git project and provider on the destination first.")?;
    if holders
        .get(&profile.account)
        .is_some_and(|holder| *holder != worker.id.0 && *holder != worker.name)
    {
        return Err("The account lease is held by another computer. Move the account to the destination in Devices first.".into());
    }
    let next = next_attempt(home, &task.id).ok_or("No successor available.")?;
    let mut successor = task_order(home, &policy, &task, target, profile, next).map_err(text)?;
    successor.handoff = Some(id.into());
    let revision = revision(home, &task.id, project).map_err(text)?;
    Ok(Move {
        id: id.into(),
        source: source.clone(),
        from: prior.worker,
        successor,
        stage: Stage::Probe,
        manifest: None,
        changes: vec![],
        revision,
    })
}

pub(super) fn preview(
    home: &mut Coordinator,
    source: &AttemptRef,
    target: &NodeKey,
    now: u64,
) -> Result<(), String> {
    orbist_trace::event!("move.preview_requested", "task": source.task_id.0);
    if Move::list(home)
        .map_err(text)?
        .iter()
        .any(|m| m.open() && m.source.task_id == source.task_id)
    {
        return Err("Review or cancel the existing move first.".into());
    }
    plan(
        home,
        source,
        target,
        &generate_handoff_id().map_err(text)?,
        now,
    )?
    .save(home)
    .map_err(text)
}

fn recheck(home: &mut Coordinator, moving: &Move, now: u64) -> Result<(), String> {
    orbist_trace::skip!("Read-only comparison against the reviewed move");
    let current = plan(
        home,
        &moving.source,
        &moving.successor.worker,
        &moving.id,
        now,
    )?;
    if current.revision != moving.revision
        || current.successor != moving.successor
        || current.from != moving.from
    {
        return Err("Instructions or setup changed. Cancel and preview again.".into());
    }
    Ok(())
}

pub(super) fn confirm(home: &mut Coordinator, id: &str, now: u64) -> Result<(), String> {
    orbist_trace::event!("move.confirm_requested");
    let mut moving = Move::list(home)
        .map_err(text)?
        .into_iter()
        .find(|m| m.id == id)
        .ok_or("Unknown move.")?;
    match moving.stage {
        Stage::Preview => {
            if moving.manifest.is_none() {
                return Err(MISSING_MANIFEST.into());
            }
            recheck(home, &moving, now)?;
            moving.stage = Stage::Import;
            moving.save(home).map_err(text)
        }
        Stage::Import
        | Stage::Fetch(_)
        | Stage::Deliver { .. }
        | Stage::Restored
        | Stage::Finished => Ok(()),
        _ => Err("Move is unavailable.".into()),
    }
}

pub(super) fn activate(home: &mut Coordinator, now: u64) -> Result<(), ReplicaError> {
    orbist_trace::skip!("Dispatch records activation atomically with the completed move");
    for mut moving in Move::list(home)? {
        if moving.stage == Stage::Restored && recheck(home, &moving, now).is_ok() {
            moving.stage = Stage::Finished;
            let change = moving.change()?;
            if let Err(reason) = home.dispatch_order(moving.successor, &[change]) {
                orbist_trace::event!("move.activation_held", "reason": reason.to_string());
            }
        }
    }
    Ok(())
}

const MISSING_MANIFEST: &str = "The transfer preview is incomplete. Cancel and preview again.";

pub(super) fn proposals(
    home: &Coordinator,
    now: u64,
) -> Result<Vec<fleet::Proposal>, ReplicaError> {
    orbist_trace::skip!("Read-only projection of persisted move progress");
    let mut cards = Vec::new();
    for moving in Move::list(home)?.into_iter().filter(Move::open) {
        let worker = &moving.successor.worker;
        let detail = match &moving.stage {
            Stage::Blocked(reason) => reason.clone(),
            Stage::Probe => "Checking destination setup.".into(),
            Stage::Export(_) => "Capturing Git changes.".into(),
            Stage::Preview => match moving.manifest.as_ref() {
                Some(manifest) => format!(
                    "{} bytes on a fresh branch. Changed paths: {}. Ignored files excluded. Sensitive files block transfer. {} starts a new session without the provider transcript.",
                    manifest.pack_bytes,
                    moving.changes.join(", "),
                    moving.successor.profile.driver
                ),
                None => MISSING_MANIFEST.into(),
            },
            Stage::Import => "Preparing a separate checkout.".into(),
            Stage::Fetch(index) | Stage::Deliver { index, .. } => {
                format!("Transferring chunk {}.", index.saturating_add(1))
            }
            Stage::Restored => "Checkout verified. Waiting for activation.".into(),
            Stage::Cancelled | Stage::Finished => continue,
        };
        let reason = if moving.stage == Stage::Preview && moving.manifest.is_none() {
            Some(MISSING_MANIFEST.into())
        } else if matches!(moving.stage, Stage::Preview | Stage::Restored) {
            if revision(
                home,
                &moving.source.task_id,
                ProjectId(moving.successor.profile.project),
            )? == moving.revision
            {
                workers(home, now)?
                    .into_iter()
                    .find(|w| &w.id == worker)
                    .map_or_else(|| Some("Reconnect the destination.".into()), |w| w.reason)
            } else {
                Some("Instructions changed. Cancel and preview again.".into())
            }
        } else {
            None
        };
        cards.push(fleet::Proposal {
            title: format!(
                "Move {} to {}",
                moving.source.task_id.0,
                home.member_name(worker).unwrap_or(&worker.0)
            ),
            blocked: moving.stage != Stage::Preview || reason.is_some(),
            detail: reason.unwrap_or(detail),
            id: moving.id.clone(),
            action: fleet::Action::ConfirmMove { id: moving.id },
        });
    }
    Ok(cards)
}
