use std::fs;

use orbist_domain::tasks::TaskId;
use orbist_engine::work::{self, ArtifactError};
use orbist_net::Transport;
use orbist_protocol::TailnetId;

use super::{Action, Unsupported};
use crate::{
    Sim,
    world::{FAILED, Scratch},
};

impl Sim {
    pub(super) fn artifact(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        match action {
            Action::Edit(name, content) if self.keeps_files(device) => {
                let path = self.folder(device)?.join(name);
                fs::write(path, content).map_err(|_| FAILED)?;
            }
            Action::Copy(name, task) => self.copy(device, name, task)?,
            Action::OpenFile(task) => self.open_file(device, task)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn keeps_files(&self, device: &str) -> bool {
        !self.world.checkpoints.has(device) && self.assigned_task(device).is_none()
    }

    fn folder(&mut self, device: &str) -> Result<std::path::PathBuf, Unsupported> {
        if !self.world.folders.contains_key(device) {
            self.world
                .folders
                .insert(device.to_owned(), Scratch::new()?);
        }
        self.world
            .folders
            .get(device)
            .map(|folder| folder.path().to_owned())
            .ok_or(FAILED)
    }

    fn copy(&mut self, device: &str, name: &str, task: &str) -> Result<(), Unsupported> {
        let source = self.folder(device)?;
        let content = work::read_confined(&source, name).map_err(|_| FAILED)?;
        let home = self.home.clone();
        let target = self.folder(&home)?;
        fs::write(target.join(name), content).map_err(|_| FAILED)?;
        work::share_artifact(
            &mut self.coordinator,
            &TaskId(task.to_owned()),
            &target,
            name,
        )
        .map_err(|_| FAILED)
    }

    fn open_file(&mut self, device: &str, task: &str) -> Result<(), Unsupported> {
        let mut viewer = self
            .nodes
            .get(device)
            .map(|node| node.transport.local_identity().clone())
            .ok_or(Unsupported("unknown device"))?;
        match self.world.faults.get(device).map(String::as_str) {
            Some("revoked") => {
                self.coordinator
                    .revoke(&viewer.node_key)
                    .map_err(|_| FAILED)?;
            }
            Some("foreign tailnet") => viewer.tailnet_id = TailnetId("other".to_owned()),
            _ => {}
        }
        self.world.openers.insert(device.to_owned());
        match work::release_artifact(&self.coordinator, &viewer, &TaskId(task.to_owned())) {
            Ok(content) => {
                let shown = String::from_utf8_lossy(&content).into_owned();
                self.world
                    .viewed
                    .insert((device.to_owned(), task.to_owned()), shown);
                Ok(())
            }
            Err(ArtifactError::Refused(refusal)) => {
                let reason = match refusal {
                    orbist_protocol::Refusal::Revoked => "revoked",
                    orbist_protocol::Refusal::ForeignTailnet => "foreign tailnet",
                    _ => "not authorized",
                };
                self.world.refuse(&self.home, reason)
            }
            Err(ArtifactError::Missing) => Ok(()),
            Err(error) => self.world.refuse(&self.home, &error.to_string()),
        }
    }
}
