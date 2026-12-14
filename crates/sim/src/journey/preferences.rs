use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::work::{self, Reach};

use super::Unsupported;
use crate::{Sim, world::FAILED};

impl Sim {
    fn project_of(&mut self, tab: &str) -> Result<ProjectId, Unsupported> {
        match self.world.open_project(tab) {
            NavigationTarget::Project(project) => Ok(project),
            NavigationTarget::Global => Err(Unsupported("no project")),
        }
    }

    pub(super) fn suggest(
        &mut self,
        device: &str,
        tab: &str,
        preference: &str,
    ) -> Result<(), Unsupported> {
        let project = self.project_of(tab)?;
        work::note_correction(&mut self.coordinator, project, preference, device)
            .map_err(|_| FAILED)
    }

    pub(super) fn promote_personal(
        &mut self,
        device: &str,
        preference: &str,
    ) -> Result<(), Unsupported> {
        let receipt = format!("{device}:{preference}");
        work::approve_preference(&mut self.coordinator, &receipt, Reach::Personal, preference)
            .map_err(|_| FAILED)
    }

    pub(super) fn preferred(&self, name: &str) -> Result<Vec<String>, Unsupported> {
        let NavigationTarget::Project(project) = self.world.target(name) else {
            return Ok(Vec::new());
        };
        work::preferences(&self.coordinator, project).map_err(|_| FAILED)
    }
}
