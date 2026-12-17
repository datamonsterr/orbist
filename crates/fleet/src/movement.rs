use std::path::PathBuf;

use orbist_domain::tasks::AttemptId;
use orbist_protocol::{Progress, ProgressStep};
use orbist_store::Scope;
use serde::{Deserialize, Serialize};

use crate::{
    CheckpointError, Durable, Follower, ReplicaError, Replicated, Reply, Request, TurnEvidence,
    capture,
    durable::{find, put},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MoveStep {
    Tasks,
    Projects,
    Files,
    LiveCopy,
    FinalCopy,
    Startup,
}

impl MoveStep {
    pub const ALL: [Self; 6] = [
        Self::Tasks,
        Self::Projects,
        Self::Files,
        Self::LiveCopy,
        Self::FinalCopy,
        Self::Startup,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Tasks => "moving started tasks",
            Self::Projects => "shipping projects",
            Self::Files => "listing files",
            Self::LiveCopy => "copying while running",
            Self::FinalCopy => "copying while stopped",
            Self::Startup => "starting on the new computer",
        }
    }

    #[must_use]
    pub fn index(self) -> u8 {
        orbist_trace::skip!("Static progress label for display");
        match self {
            Self::Tasks => 0,
            Self::Projects => 1,
            Self::Files => 2,
            Self::LiveCopy => 3,
            Self::FinalCopy => 4,
            Self::Startup => 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum StartupPhase {
    Checking,
    Installing,
    Cloning,
    Starting,
}

impl StartupPhase {
    #[must_use]
    pub fn label(self) -> &'static str {
        orbist_trace::skip!("Static progress label for display");
        match self {
            Self::Checking => "checking",
            Self::Installing => "installing",
            Self::Cloning => "cloning",
            Self::Starting => "starting",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MoveStatus {
    Active,
    Completed,
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
pub enum MoveError {
    #[error("another home move is active")]
    Busy,
    #[error("a move cannot go back or skip a step")]
    Backwards,
    #[error("the move has already ended")]
    Finished,
    #[error("the new computer refused: {0}")]
    Refused(String),
    #[error("the new computer is not answering")]
    Unreachable,
    #[error(transparent)]
    Copy(#[from] CheckpointError),
    #[error(transparent)]
    Durability(#[from] ReplicaError),
}

pub struct Project {
    pub name: String,
    pub root: PathBuf,
}

pub(crate) fn shipment(moving: &str, project: &str) -> AttemptId {
    AttemptId(format!("{moving}/{project}"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeMove {
    pub id: String,
    pub source: String,
    pub target: String,
    pub step: MoveStep,
    pub receiver: Option<StartupPhase>,
    pub status: MoveStatus,
}

impl HomeMove {
    pub fn start(
        log: &mut (impl Durable + ?Sized),
        id: &str,
        source: &str,
        target: &str,
    ) -> Result<Self, MoveError> {
        orbist_trace::skip!("Coordinator traces the start with the move identifier");
        for record in log.records(Scope::Moves)? {
            if record.key.starts_with(crate::transfer::PREFIX)
                || record.key.starts_with("task-move/")
            {
                continue;
            }
            let mut other: Self =
                serde_json::from_value(record.value).map_err(ReplicaError::from)?;
            if other.status != MoveStatus::Active {
                continue;
            }
            if other.source == source {
                return Err(MoveError::Busy);
            }
            other.cancel(log)?;
        }
        let moving = Self {
            id: id.to_owned(),
            source: source.to_owned(),
            target: target.to_owned(),
            step: MoveStep::Tasks,
            receiver: None,
            status: MoveStatus::Active,
        };
        moving.save(log)?;
        Ok(moving)
    }

    pub fn load(log: &(impl Durable + ?Sized), id: &str) -> Result<Option<Self>, ReplicaError> {
        find(log, Scope::Moves, id)
    }

    pub fn list(log: &(impl Durable + ?Sized)) -> Result<Vec<Self>, ReplicaError> {
        orbist_trace::skip!("Read-only listing of stored home moves");
        let mut moves = Vec::new();
        for record in log.records(Scope::Moves)? {
            if record.key.starts_with(crate::transfer::PREFIX)
                || record.key.starts_with("task-move/")
            {
                continue;
            }
            moves.push(serde_json::from_value(record.value).map_err(ReplicaError::from)?);
        }
        Ok(moves)
    }

    pub fn advance(
        &mut self,
        log: &mut (impl Durable + ?Sized),
        step: MoveStep,
        receiver: Option<StartupPhase>,
    ) -> Result<(), MoveError> {
        self.check_active()?;
        let next = MoveStep::ALL
            .into_iter()
            .find(|candidate| *candidate > self.step);
        let forward = (step == self.step && receiver >= self.receiver) || Some(step) == next;
        if !forward {
            return Err(MoveError::Backwards);
        }
        self.commit(log, |moving| {
            moving.step = step;
            moving.receiver = receiver;
        })
    }

    pub fn complete(&mut self, log: &mut (impl Durable + ?Sized)) -> Result<(), MoveError> {
        self.check_active()?;
        if self.step != MoveStep::Startup {
            return Err(MoveError::Backwards);
        }
        self.commit(log, |moving| moving.status = MoveStatus::Completed)
    }

    pub fn cancel(&mut self, log: &mut (impl Durable + ?Sized)) -> Result<(), MoveError> {
        self.check_active()?;
        self.commit(log, |moving| moving.status = MoveStatus::Cancelled)
    }

    pub fn drive<F: Follower + Send>(
        &mut self,
        home: &mut Replicated<F>,
        target: &mut impl Follower,
        projects: &[Project],
        now: u64,
    ) -> Result<(), MoveError> {
        orbist_trace::skip!("External receiver uses the same durable move transitions");
        self.drive_with(home, Some(target), projects, now)
    }
    pub(crate) fn drive_with<F: Follower + Send>(
        &mut self,
        home: &mut Replicated<F>,
        target: Option<&dyn Follower>,
        projects: &[Project],
        now: u64,
    ) -> Result<(), MoveError> {
        orbist_trace::skip!("Progress is recorded by the coordinator at each durable transition");
        self.check_active()?;
        let moved = self.perform(home, target, projects, now);
        if let Err(MoveError::Refused(_) | MoveError::Copy(_) | MoveError::Unreachable) = moved {
            self.cancel(home)?;
        }
        moved
    }

    fn perform<F: Follower + Send>(
        &mut self,
        home: &mut Replicated<F>,
        target: Option<&dyn Follower>,
        projects: &[Project],
        now: u64,
    ) -> Result<(), MoveError> {
        orbist_trace::skip!("Move stage actions record their own outcomes");
        let stage = |home: &Replicated<F>, projects: &[Project]| {
            self.stage(
                target
                    .or_else(|| home.receiver(&self.target))
                    .ok_or(MoveError::Unreachable)?,
                projects,
            )
        };
        match self.step {
            MoveStep::Tasks => {
                stage(home, &[])?;
                self.advance(home, MoveStep::Projects, None)
            }
            MoveStep::Projects => {
                self.ship(home, projects, now)?;
                self.advance(home, MoveStep::Files, None)
            }
            MoveStep::Files => self.advance(home, MoveStep::LiveCopy, None),
            MoveStep::LiveCopy => {
                self.ship(home, projects, now)?;
                stage(home, projects)?;
                self.advance(home, MoveStep::FinalCopy, None)
            }
            MoveStep::FinalCopy => {
                self.ship(home, projects, now)?;
                stage(home, projects)?;
                self.advance(home, MoveStep::Startup, Some(StartupPhase::Checking))
            }
            MoveStep::Startup => match target {
                Some(mut peer) => Ok(home.hand_off(&mut peer)?),
                None => Ok(home.planned_takeover(&self.target)?),
            },
        }
    }

    fn ship(
        &self,
        home: &mut impl Durable,
        projects: &[Project],
        now: u64,
    ) -> Result<(), MoveError> {
        for project in projects {
            let evidence = TurnEvidence {
                attempt: shipment(&self.id, &project.name),
                objective: format!("Move home to {}", self.target),
                acceptance: Vec::new(),
                completed: Vec::new(),
                tool_results: Vec::new(),
                provider_session: None,
                artifacts: Vec::new(),
            };
            capture(&project.root, evidence, home, now)?;
        }
        Ok(())
    }

    fn stage(&self, target: &dyn Follower, projects: &[Project]) -> Result<(), MoveError> {
        orbist_trace::skip!("Replica traces receiver staging");
        let request = Request::Stage {
            moving: self.id.clone(),
            projects: projects
                .iter()
                .map(|project| project.name.clone())
                .collect(),
        };
        match target.call(request) {
            Some(Reply::Staged(None)) => Ok(()),
            Some(Reply::Staged(Some(reason))) => Err(MoveError::Refused(reason)),
            _ => Err(MoveError::Unreachable),
        }
    }

    pub fn finish(&mut self, log: &mut (impl Durable + ?Sized)) -> Result<(), MoveError> {
        for phase in [
            StartupPhase::Installing,
            StartupPhase::Cloning,
            StartupPhase::Starting,
        ] {
            if self.receiver < Some(phase) {
                self.advance(log, MoveStep::Startup, Some(phase))?;
            }
        }
        self.complete(log)
    }

    #[must_use]
    pub fn writer(&self) -> Option<&str> {
        match self.status {
            MoveStatus::Completed => Some(&self.target),
            MoveStatus::Active if self.step >= MoveStep::FinalCopy => None,
            MoveStatus::Active | MoveStatus::Cancelled => Some(&self.source),
        }
    }

    #[must_use]
    pub fn progress(&self) -> Progress {
        Progress {
            stage: self.step.name().to_owned(),
            text: format!("Moving home from {} to {}", self.source, self.target),
            steps: Some(
                MoveStep::ALL
                    .into_iter()
                    .map(|step| ProgressStep {
                        name: step.name().to_owned(),
                        done: step < self.step || self.status == MoveStatus::Completed,
                    })
                    .collect(),
            ),
        }
    }

    fn check_active(&self) -> Result<(), MoveError> {
        if self.status == MoveStatus::Active {
            Ok(())
        } else {
            Err(MoveError::Finished)
        }
    }

    fn commit(
        &mut self,
        log: &mut (impl Durable + ?Sized),
        change: impl FnOnce(&mut Self),
    ) -> Result<(), MoveError> {
        let mut next = self.clone();
        change(&mut next);
        next.save(log)?;
        *self = next;
        Ok(())
    }

    fn save(&self, log: &mut (impl Durable + ?Sized)) -> Result<(), ReplicaError> {
        log.record(&[put(Scope::Moves, &self.id, self, 0)?])
    }
}
