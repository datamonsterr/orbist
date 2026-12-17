use std::collections::BTreeMap;

use orbist_domain::{
    plan::{Plan, PlanError, Step, StepState},
    tasks::TaskId,
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::Refusal;
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, thiserror::Error)]
pub enum CrewError {
    #[error("no such plan")]
    Unknown,
    #[error("the report belongs to a replaced revision of its step")]
    Outdated,
    #[error("the plan refused the change: {0:?}")]
    Plan(PlanError),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

impl From<PlanError> for CrewError {
    fn from(error: PlanError) -> Self {
        Self::Plan(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub step: TaskId,
    pub revision: u64,
    pub outcome: Outcome,
    pub outputs: Vec<String>,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Settled,
    Held(TaskId),
}

#[derive(Serialize, Deserialize)]
struct Crew {
    plan: Plan,
    buffered: BTreeMap<TaskId, Report>,
    reviews: Vec<Report>,
    started: Option<TaskId>,
}

fn key(name: &str) -> String {
    format!("plan/{name}")
}

fn load(home: &Coordinator, name: &str) -> Result<Crew, CrewError> {
    journal::get(home, &key(name))?.ok_or(CrewError::Unknown)
}

fn save(home: &mut Coordinator, name: &str, crew: &Crew) -> Result<(), CrewError> {
    let change = journal::put(key(name), crew)?;
    Ok(home.commit_with(None, &[change])?)
}

fn settle(plan: &mut Plan, step: &TaskId, outcome: Outcome) -> Result<(), PlanError> {
    match outcome {
        Outcome::Succeeded => plan.succeed(step).map(drop),
        Outcome::Failed => plan.fail(step),
    }
}

impl Crew {
    fn present(&mut self) -> Result<(), PlanError> {
        while let Some(step) = self
            .buffered
            .keys()
            .find(|step| self.plan.state(step) == Some(StepState::Ready))
            .cloned()
        {
            if let Some(report) = self.buffered.remove(&step) {
                settle(&mut self.plan, &step, report.outcome)?;
                self.reviews.push(report);
            }
        }
        Ok(())
    }
}

pub fn open_plan(
    home: &mut Coordinator,
    name: &str,
    steps: impl IntoIterator<Item = Step>,
) -> Result<(), CrewError> {
    let mut plan = Plan::new(steps)?;
    plan.release();
    save(
        home,
        name,
        &Crew {
            plan,
            buffered: BTreeMap::new(),
            reviews: Vec::new(),
            started: None,
        },
    )?;
    orbist_trace::event!("plan.opened", "plan": name);
    Ok(())
}

pub fn revise_plan(
    home: &mut Coordinator,
    name: &str,
    steps: impl IntoIterator<Item = Step>,
) -> Result<(), CrewError> {
    let mut crew = load(home, name)?;
    crew.plan.revise(steps)?;
    let plan = &crew.plan;
    let current = |report: &Report| plan.changed_at(&report.step) == Some(report.revision);
    crew.buffered.retain(|_, report| current(report));
    crew.reviews.retain(current);
    crew.started = crew
        .started
        .take()
        .filter(|step| plan.state(step) == Some(StepState::Ready));
    crew.present()?;
    save(home, name, &crew)?;
    orbist_trace::event!("plan.revised", "plan": name);
    Ok(())
}

pub fn plan(home: &Coordinator, name: &str) -> Result<Plan, CrewError> {
    Ok(load(home, name)?.plan)
}

pub fn reviews(home: &Coordinator, name: &str) -> Result<Vec<Report>, CrewError> {
    Ok(load(home, name)?.reviews)
}

pub fn review_view(
    home: &Coordinator,
    reviewer: &TaskId,
) -> Result<Option<orbist_protocol::local::ReviewView>, ReplicaError> {
    use orbist_protocol::local::{ReportView, ReviewView};
    orbist_trace::skip!("Read-only ordered review projection on every task refresh");
    let Some(crew) = journal::get::<Crew>(home, &key(&format!("review/{}", reviewer.0)))? else {
        return Ok(None);
    };
    let Some(step) = crew.plan.step(reviewer) else {
        return Ok(None);
    };
    let mut view = ReviewView {
        revision: crew.plan.revision(),
        brief: step.work.clone(),
        reports: Vec::new(),
        ready: crew.plan.state(reviewer) == Some(StepState::Ready),
        evidence: None,
    };
    for report in crew.reviews {
        let body = report.outputs.join("\n");
        if report.step == *reviewer {
            view.evidence = Some(body);
        } else {
            view.reports.push(ReportView {
                task: report.step.0,
                revision: report.revision,
                body,
                evidence: report.evidence,
            });
        }
    }
    Ok(Some(view))
}

pub fn report(home: &mut Coordinator, name: &str, report: Report) -> Result<(), CrewError> {
    let mut crew = load(home, name)?;
    if crew.plan.changed_at(&report.step) != Some(report.revision) {
        return Err(CrewError::Outdated);
    }
    if crew.reviews.iter().any(|seen| seen.step == report.step) {
        return Ok(());
    }
    crew.buffered.insert(report.step.clone(), report);
    crew.present()?;
    save(home, name, &crew)
}

pub fn run_plan(
    home: &mut Coordinator,
    name: &str,
    mut execute: impl FnMut(&Step) -> Option<Outcome>,
) -> Result<Progress, CrewError> {
    let mut crew = load(home, name)?;
    loop {
        if let Some(step) = crew.started {
            return Ok(Progress::Held(step));
        }
        let Some(step) = crew
            .plan
            .ids()
            .find(|step| crew.plan.state(step) == Some(StepState::Ready))
            .and_then(|step| crew.plan.step(step))
            .cloned()
        else {
            return Ok(Progress::Settled);
        };
        crew.started = Some(step.id.clone());
        save(home, name, &crew)?;
        if let Some(outcome) = execute(&step) {
            settle(&mut crew.plan, &step.id, outcome)?;
            crew.started = None;
            save(home, name, &crew)?;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPlanInfo {
    pub dependencies: Vec<String>,
    pub ready: bool,
    pub blocked: bool,
    pub backlogged: bool,
    pub tags: Vec<String>,
    pub steps: Vec<orbist_protocol::PlanStepView>,
}

fn backlog_key(task: &TaskId) -> String {
    orbist_trace::skip!("Pure key helper for task backlog state");
    format!("backlog/{}", task.0)
}

pub fn set_task_backlog(
    home: &mut Coordinator,
    task: &TaskId,
    backlogged: bool,
) -> Result<(), ReplicaError> {
    let change = if backlogged {
        journal::put(backlog_key(task), &true)?
    } else {
        journal::delete(backlog_key(task))
    };
    home.commit_with(None, &[change])
        .map_err(|_| ReplicaError::Unreplicated)?;
    orbist_trace::event!(
        "task.backlog_updated",
        "task": task.0,
        "backlogged": backlogged,
    );
    Ok(())
}

pub fn is_task_backlogged(home: &Coordinator, task: &TaskId) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only backlog check during view projection");
    Ok(journal::get::<bool>(home, &backlog_key(task))?.unwrap_or(false))
}

fn step_views(crew: &Crew) -> Vec<orbist_protocol::PlanStepView> {
    use orbist_protocol::{PlanStepState, PlanStepView};
    orbist_trace::skip!("Pure projection of plan steps into protocol views");
    crew.plan
        .ids()
        .filter_map(|id| {
            let step = crew.plan.step(id)?;
            let state = match crew.plan.state(id)? {
                StepState::Waiting => PlanStepState::Waiting,
                StepState::Ready => {
                    if crew.started.as_ref() == Some(id) {
                        PlanStepState::Working
                    } else {
                        PlanStepState::Ready
                    }
                }
                StepState::Succeeded => PlanStepState::Succeeded,
                StepState::Failed => PlanStepState::Failed,
                StepState::Blocked => PlanStepState::Blocked,
            };
            Some(PlanStepView {
                id: step.id.0.clone(),
                title: step.work.clone(),
                state,
                parents: step.parents.iter().map(|parent| parent.0.clone()).collect(),
                tags: step.tags.iter().cloned().collect(),
            })
        })
        .collect()
}

pub fn task_plan_info(
    home: &Coordinator,
    task: &TaskId,
) -> Result<Option<TaskPlanInfo>, ReplicaError> {
    orbist_trace::skip!("Read-only task plan projection on every task refresh");
    let explicit_backlog = is_task_backlogged(home, task)?
        || journal::get::<serde_json::Value>(home, &journal::held_key(&task.0))?.is_some();
    let mut entries = journal::entries::<Crew>(home, "plan/")?;
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    let steps_key = format!("plan/steps/{}", task.0);
    for (entry_key, crew) in &entries {
        if entry_key.starts_with("plan/review/") {
            continue;
        }
        if let Some(step) = crew.plan.step(task) {
            let state = crew.plan.state(task);
            let ready = state == Some(StepState::Ready);
            let blocked = matches!(state, Some(StepState::Waiting | StepState::Blocked));
            let backlogged = explicit_backlog || step.tags.contains("backlog");
            return Ok(Some(TaskPlanInfo {
                dependencies: step.parents.iter().map(|parent| parent.0.clone()).collect(),
                ready,
                blocked,
                backlogged,
                tags: step.tags.iter().cloned().collect(),
                steps: step_views(crew),
            }));
        }
        if entry_key == &steps_key {
            return Ok(Some(TaskPlanInfo {
                dependencies: Vec::new(),
                ready: !explicit_backlog,
                blocked: false,
                backlogged: explicit_backlog,
                tags: Vec::new(),
                steps: step_views(crew),
            }));
        }
    }
    if explicit_backlog {
        return Ok(Some(TaskPlanInfo {
            dependencies: Vec::new(),
            ready: false,
            blocked: false,
            backlogged: true,
            tags: Vec::new(),
            steps: Vec::new(),
        }));
    }
    Ok(None)
}

pub fn is_task_blocked(home: &Coordinator, task: &TaskId) -> Result<bool, ReplicaError> {
    orbist_trace::skip!("Read-only dependency readiness check before launch");
    for (entry_key, crew) in journal::entries::<Crew>(home, "plan/")? {
        if entry_key.starts_with("plan/review/") {
            continue;
        }
        if matches!(
            crew.plan.state(task),
            Some(StepState::Waiting | StepState::Blocked)
        ) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn advance_plans_for_task(
    home: &mut Coordinator,
    task: &TaskId,
    outcome: Outcome,
) -> Result<Vec<TaskId>, CrewError> {
    let mut entries = journal::entries::<Crew>(home, "plan/")?;
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    let mut released = Vec::new();
    for (entry_key, mut crew) in entries {
        if entry_key.starts_with("plan/review/") {
            continue;
        }
        if crew.plan.state(task) != Some(StepState::Ready) {
            continue;
        }
        let name = entry_key.strip_prefix("plan/").unwrap_or(&entry_key);
        match outcome {
            Outcome::Succeeded => {
                for next in crew.plan.succeed(task)? {
                    if !released.contains(&next) {
                        released.push(next);
                    }
                }
            }
            Outcome::Failed => crew.plan.fail(task)?,
        }
        crew.started = crew.started.take().filter(|held| held != task);
        crew.present()?;
        save(home, name, &crew)?;
        orbist_trace::event!(
            "plan.step_resolved",
            "plan": name,
            "step": task.0,
            "outcome": match outcome {
                Outcome::Succeeded => "succeeded",
                Outcome::Failed => "failed",
            },
        );
    }
    Ok(released)
}

pub fn resolve_step(
    home: &mut Coordinator,
    name: &str,
    step: &TaskId,
    outcome: Outcome,
) -> Result<(), CrewError> {
    let mut crew = load(home, name)?;
    settle(&mut crew.plan, step, outcome)?;
    crew.started = crew.started.take().filter(|held| held != step);
    crew.present()?;
    save(home, name, &crew)?;
    orbist_trace::event!(
        "plan.step_resolved",
        "plan": name,
        "step": step.0,
        "outcome": match outcome {
            Outcome::Succeeded => "succeeded",
            Outcome::Failed => "failed",
        },
    );
    Ok(())
}
