use std::collections::BTreeSet;

use orbist_engine::work::{self, OutsideEvent, admit_rule};

use super::{Action, Unsupported};
use crate::{Sim, world::FAILED};

const ACTIONS: [&str; 2] = ["check", "notify"];
const DOWNGRADED: &str = "unsupported action";

impl Sim {
    pub(super) fn outside(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        match action {
            Action::IntakeRule(project, kind) => {
                let target = self.world.open_project(project);
                work::set_intake_rule(&mut self.coordinator, target, kind).map_err(|_| FAILED)?;
            }
            Action::Emit(kind, project, text) => {
                let event = (device.to_owned(), project.to_owned(), text.to_owned());
                self.world.outbox.insert(kind.to_owned(), event);
                self.send_event(kind)?;
            }
            Action::Replay(kind) if self.world.outbox.contains_key(kind) => {
                self.send_event(kind)?;
            }
            Action::Launch(rule) if rule.starts_with("rule:") => self.launch_rule()?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn send_event(&mut self, kind: &str) -> Result<(), Unsupported> {
        let Some((device, project, text)) = self.world.outbox.get(kind).cloned() else {
            return Ok(());
        };
        if !self.world.connected(&device, &self.home) {
            return Ok(());
        }
        let peer = self.claimed(&device)?;
        let event = OutsideEvent {
            id: kind,
            kind,
            target: self.world.open_project(&project),
            text: &text,
        };
        work::receive_event(&mut self.coordinator, &peer, &event)
            .map(drop)
            .map_err(|_| FAILED)
    }

    fn launch_rule(&mut self) -> Result<(), Unsupported> {
        let downgraded = self.world.faults.values().any(|fault| fault == DOWNGRADED);
        let supported: BTreeSet<&str> = ACTIONS.into_iter().skip(usize::from(downgraded)).collect();
        match admit_rule(&ACTIONS, &supported) {
            Ok(()) => Ok(()),
            Err(refused) => self.world.refuse(&self.home, &refused.to_string()),
        }
    }
}
