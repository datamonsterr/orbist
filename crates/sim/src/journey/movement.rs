use orbist_fleet::{MoveStep, StartupPhase};

use super::{Action, Record, Unsupported};
use crate::{Sim, world::FAILED};

pub(super) fn stage(step: MoveStep) -> &'static str {
    match step {
        MoveStep::Tasks => "tasks",
        MoveStep::Projects => "projects",
        MoveStep::Files => "list",
        MoveStep::LiveCopy => "live",
        MoveStep::FinalCopy => "final",
        MoveStep::Startup => "startup",
    }
}

pub(super) fn phase(phase: StartupPhase) -> &'static str {
    match phase {
        StartupPhase::Checking => "checking",
        StartupPhase::Installing => "installing",
        StartupPhase::Cloning => "cloning",
        StartupPhase::Starting => "starting",
    }
}

impl Sim {
    pub(super) fn relocate(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        match action {
            Action::Handoff(target) => self.world.hand_off_home(target)?,
            Action::MoveHome(target) => {
                self.world.start_move(target)?;
            }
            Action::AdvanceMove(wanted) => {
                self.world
                    .drive_move(|moving| stage(moving.step) == wanted)?;
            }
            Action::Replay("previous progress") => {}
            Action::Launch(_) if self.world.deposed(device) => {
                self.world
                    .refusals
                    .entry(device.to_owned())
                    .or_default()
                    .push("fenced".to_owned());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn relocated(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        let moving = || self.world.home_move(device);
        let election = || {
            let writer = self.world.writer(device)?;
            let replica = self.world.replica(&writer)?;
            let election = replica.lock().election().cloned();
            election.ok_or(FAILED)
        };
        Some(match record {
            Record::MoveStage => moving().map(|moving| vec![stage(moving.step).to_owned()]),
            Record::ReceiverProgress => moving().map(|moving| {
                moving
                    .receiver
                    .map(|receiver| phase(receiver).to_owned())
                    .into_iter()
                    .collect()
            }),
            Record::AuthorityEvents => Ok(self.world.authority_events.clone()),
            Record::Fenced => election().map(|election| {
                election
                    .won
                    .then_some(election.deposed)
                    .into_iter()
                    .collect()
            }),
            Record::Votes => election().map(|election| election.votes),
            _ => return None,
        })
    }
}
