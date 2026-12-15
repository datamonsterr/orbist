use orbist_engine::desktop::dispatch_recovery;
use orbist_engine::execution::{
    attempts, finish_attempt, interrupted, record_start, resumed, save_point, service_starts,
    start_attempt,
};

use super::{Action, Record, Unsupported};
use crate::{Sim, world::FAILED};

const BEFORE_DISPATCH: &str = "recovery before dispatch";

impl Sim {
    pub(super) fn serve(&mut self, device: &str, action: Action<'_>) -> Result<bool, Unsupported> {
        if device != self.home {
            return Ok(false);
        }
        match action {
            Action::Launch(task) => {
                let mut journal = self.world.journal(&self.world.home)?;
                start_attempt(&mut journal, task).map_err(|_| FAILED)?;
                return Ok(false);
            }
            Action::Finish(task) => {
                let mut journal = self.world.journal(&self.world.home)?;
                finish_attempt(&mut journal, task).map_err(|_| FAILED)?;
                return Ok(false);
            }
            Action::SaveProgress(task, point) => {
                let mut journal = self.world.journal(&self.world.home)?;
                save_point(&mut journal, task, point).map_err(|_| FAILED)?;
            }
            Action::InterruptSave(task, point, boundary) => {
                if boundary == "after publish" {
                    let mut journal = self.world.journal(&self.world.home)?;
                    save_point(&mut journal, task, point).map_err(|_| FAILED)?;
                }
            }
            Action::CrashAt(BEFORE_DISPATCH) => self.world.crashes_in_recovery = true,
            Action::Reboot => {
                let home = self.home.clone();
                self.kill(&home);
                self.restart_service("boot")?;
            }
            Action::OpenWindow | Action::CloseWindow => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn supervise(&mut self) -> Result<(), Unsupported> {
        if std::mem::take(&mut self.world.supervised) {
            self.restart_service("crash")?;
        }
        Ok(())
    }

    pub(super) fn restart_service(&mut self, cause: &str) -> Result<(), Unsupported> {
        let home = self.home.clone();
        self.restart(&home);
        self.world.supervised = false;
        let mut journal = self.world.journal(&self.world.home)?;
        record_start(&mut journal, cause).map_err(|_| FAILED)?;
        if std::mem::take(&mut self.world.crashes_in_recovery) {
            return self.restart_service("crash");
        }
        for known in interrupted(&journal).map_err(|_| FAILED)? {
            dispatch_recovery(&mut journal, &known.task).map_err(|_| FAILED)?;
        }
        Ok(())
    }

    pub(crate) fn expects_supervisor(&self) -> bool {
        self.world
            .journal(&self.world.home)
            .ok()
            .and_then(|journal| attempts(&journal).ok())
            .is_some_and(|known| known.iter().any(|attempt| !attempt.finished))
    }

    pub(super) fn service_record(&self, record: Record<'_>) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(match record {
            Record::ServiceStarts => service_starts(&journal).map_err(|_| FAILED)?,
            Record::ResumedFrom => resumed(&journal).map_err(|_| FAILED)?,
            Record::ActiveAttempts => attempts(&journal)
                .map_err(|_| FAILED)?
                .into_iter()
                .filter(|known| !known.finished)
                .map(|known| known.task)
                .collect(),
            _ => return Err(Unsupported("record")),
        })
    }
}
