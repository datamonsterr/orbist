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
