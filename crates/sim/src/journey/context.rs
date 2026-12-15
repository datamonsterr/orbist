use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::work::{self, SteerError};
use orbist_protocol::STEERING;

use super::Unsupported;
use crate::{Sim, world::FAILED};

impl Sim {
    fn assigned_project(&self) -> Result<ProjectId, Unsupported> {
        match self.world.orders.last().map(|(_, order)| order.target) {
            Some(NavigationTarget::Project(project)) => Ok(project),
            _ => Err(Unsupported("no assigned project")),
        }
    }

    pub(super) fn remember(&mut self, subject: &str, outcome: &str) -> Result<(), Unsupported> {
        let project = self.assigned_project()?;
        work::remember(&mut self.coordinator, project, subject, outcome).map_err(|_| FAILED)
    }

    pub(super) fn recalled(&self, name: &str) -> Result<Vec<String>, Unsupported> {
        let NavigationTarget::Project(project) = self.world.target(name) else {
            return Ok(Vec::new());
        };
        work::recall(&self.coordinator, project).map_err(|_| FAILED)
    }

    fn lose_standing(&mut self, device: &str) -> Result<(), Unsupported> {
        let fault = self.world.faults.get(device).cloned();
        let key = self.node_key(device)?;
        match fault.as_deref() {
            Some("revoked") => self.coordinator.revoke(&key),
            Some("unsupported") => self.coordinator.withdraw_capability(&key, STEERING),
            _ => Ok(()),
        }
        .map_err(|_| FAILED)
    }

    pub(super) fn open_history(&mut self, device: &str, name: &str) -> Result<(), Unsupported> {
        self.lose_standing(device)?;
        let reader = self.sender(device)?;
        let target = self.world.target(name);
        self.world.opened.insert(device.to_owned(), target);
        match work::shared_context(&self.coordinator, &reader, target) {
            Ok(context) => {
                self.world.payloads.insert(device.to_owned(), context);
                Ok(())
            }
            Err(refusal) => self.settle_steer(Err(refusal)),
        }
    }

    pub(super) fn send_correction(
        &mut self,
        device: &str,
        correction: &str,
    ) -> Result<bool, Unsupported> {
        let Some(target) = self.world.opened.get(device).copied() else {
            return Ok(false);
        };
        let sender = self.sender(device)?;
        let outcome: Result<(), SteerError> =
            work::correct_context(&mut self.coordinator, &sender, target, 0, correction);
        self.settle_steer(outcome)?;
        Ok(true)
    }
}
