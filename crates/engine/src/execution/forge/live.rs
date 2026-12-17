//! One durable delivery per detached task revision. An interrupted write stays
//! claimed until its outcome can be established, including across restarts.
use orbist_domain::{projects::ProjectId, tasks::TaskId};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{CardKind, CardView};
use serde::{Deserialize, Serialize};

use crate::{desktop, journal, work};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Step {
    Open,
    Check,
    Review,
    Merge,
    Deploy,
    Complete,
    Cancelled,
}

impl Step {
    #[must_use]
    pub fn label(self) -> &'static str {
        orbist_trace::skip!("Static desktop action labels");
        match self {
            Self::Open => "Open PR",
            Self::Check => "Check",
            Self::Review => "Independent review",
            Self::Merge => "Merge",
            Self::Deploy => "Deploy",
            Self::Complete => "Deployed",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Release {
    pub task: TaskId,
    pub project: ProjectId,
    pub mode: usize,
    pub head: String,
    pub base: String,
    pub author: String,
    pub repo: String,
    pub login: String,
    pub pr: String,
    pub reviewer: String,
    pub merged: String,
    pub step: Step,
    pub pending: bool,
    pub approved: bool,
    pub hold: String,
    pub manual_merge: bool,
    pub version: u64,
}

const PREFIX: &str = "forge/release/";

pub fn releases(home: &Coordinator) -> Result<Vec<Release>, ReplicaError> {
    orbist_trace::skip!("Read-only delivery queue for the coordinator");
    journal::list(home, PREFIX)
}

pub fn release(home: &Coordinator, task: &TaskId) -> Result<Option<Release>, ReplicaError> {
    orbist_trace::skip!("Read-only card lookup");
    journal::get(home, &format!("{PREFIX}{}", task.0))
}

impl Release {
    pub fn stage(
        home: &mut Coordinator,
        project: &desktop::Project,
        run: &desktop::Run,
        head: String,
        base: String,
        repo: String,
    ) -> Result<(), ReplicaError> {
        let task = TaskId(run.task.clone());
        if let Some(old) = release(home, &task)?
            && (old.head == head || old.pending || old.step == Step::Deploy)
        {
            return Ok(());
        }
        orbist_trace::event!("delivery.staged","task":task.0);
        work::propose_head(home, &task, &run.account, &head)
            .map_err(|_| ReplicaError::Unreplicated)?;
        let mut staged = Self {
            task,
            project: project.id,
            mode: project.settings.delivery,
            head,
            base,
            repo,
            author: run.account.clone(),
            login: String::new(),
            pr: String::new(),
            reviewer: String::new(),
            merged: String::new(),
            step: if project.settings.delivery == 1 {
                Step::Check
            } else {
                Step::Open
            },
            approved: false,
            pending: false,
            hold: String::new(),
            manual_merge: false,
            version: 0,
        };
        staged.save(home)
    }

    pub fn save(&mut self, home: &mut Coordinator) -> Result<(), ReplicaError> {
        orbist_trace::event!("delivery.changed","task":self.task.0,"step":self.step,"pending":self.pending);
        self.version += 1;
        let put = journal::put(format!("{PREFIX}{}", self.task.0), self)?;
        home.commit_with(None, &[put])
            .map_err(|_| ReplicaError::Unreplicated)
    }

    #[must_use]
    pub fn card(&self) -> CardView {
        orbist_trace::skip!("Pure delivery projection from durable receipts");
        let mode = match self.mode {
            1 => "Local merge",
            2 => "Batch",
            _ => "Pull request",
        };
        let action = if self.pending {
            "In progress or awaiting reconciliation"
        } else {
            self.step.label()
        };
        let mut lead = format!("{mode} · {action}\nRevision {}", self.head);
        for (label, value) in [
            ("PR", &self.pr),
            ("Reviewed by", &self.reviewer),
            ("Merged", &self.merged),
            ("Held", &self.hold),
        ] {
            if !value.is_empty() {
                lead.push_str(&format!("\n{label} · {value}"));
            }
        }
        let active = !self.pending && !matches!(self.step, Step::Complete | Step::Cancelled);
        CardView {
            id: format!("delivery/{}", self.task.0),
            task: self.task.0.clone(),
            kind: if active {
                CardKind::Merge
            } else {
                CardKind::Evidence
            },
            update: format!("{}:{}:{}", self.head, self.version, self.step.label()),
            lead,
        }
    }
}
