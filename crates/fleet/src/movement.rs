use orbist_protocol::{Progress, ProgressStep};
use orbist_store::Scope;
use serde::{Deserialize, Serialize};

use crate::{
    Durable, ReplicaError,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum StartupPhase {
    Checking,
    Installing,
    Cloning,
    Starting,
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
    #[error(transparent)]
    Durability(#[from] ReplicaError),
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
        log: &mut impl Durable,
        id: &str,
        source: &str,
        target: &str,
    ) -> Result<Self, MoveError> {
        for record in log.records(Scope::Moves)? {
            let other: Self = serde_json::from_value(record.value).map_err(ReplicaError::from)?;
            if other.status == MoveStatus::Active {
                return Err(MoveError::Busy);
            }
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

    pub fn load(log: &impl Durable, id: &str) -> Result<Option<Self>, ReplicaError> {
        find(log, Scope::Moves, id)
    }

    pub fn advance(
        &mut self,
        log: &mut impl Durable,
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

    pub fn complete(&mut self, log: &mut impl Durable) -> Result<(), MoveError> {
        self.check_active()?;
        if self.step != MoveStep::Startup {
            return Err(MoveError::Backwards);
        }
        self.commit(log, |moving| moving.status = MoveStatus::Completed)
    }

    pub fn cancel(&mut self, log: &mut impl Durable) -> Result<(), MoveError> {
        self.check_active()?;
        self.commit(log, |moving| moving.status = MoveStatus::Cancelled)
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
        log: &mut impl Durable,
        change: impl FnOnce(&mut Self),
    ) -> Result<(), MoveError> {
        let mut next = self.clone();
        change(&mut next);
        next.save(log)?;
        *self = next;
        Ok(())
    }

    fn save(&self, log: &mut impl Durable) -> Result<(), ReplicaError> {
        log.record(&[put(Scope::Moves, &self.id, self, 0)?])
    }
}
