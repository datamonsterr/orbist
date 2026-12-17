use std::{fs, num::NonZeroUsize};

use orbist_domain::tasks::TaskId;
use orbist_engine::work::{self, ArtifactError, Installed};
use orbist_net::Transport;
use orbist_protocol::TailnetId;

use super::{Action, Unsupported};
use crate::{
    Sim,
    world::{FAILED, Scratch},
};

const CHUNK: NonZeroUsize = NonZeroUsize::MIN.saturating_add(1);
const STAGING: &str = "staging";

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
            Action::Replay(task) if self.world.transfers.contains_key(task) => {
                let (sender, name) = self.world.transfers.get(task).cloned().ok_or(FAILED)?;
                self.copy(&sender, &name, task)?;
            }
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
        self.world
            .transfers
            .insert(task.to_owned(), (device.to_owned(), name.to_owned()));
        let source = self.folder(device)?;
        let (manifest, chunks) = work::snapshot(&source, name, CHUNK).map_err(|_| FAILED)?;
        let home = self.home.clone();
        let target = self.folder(&home)?;
        let staging = self.folder(STAGING)?;
        let fault = self.world.faults.get(device).cloned();
        let interrupted = ["partition mid-copy", "disk full"]
            .iter()
            .any(|point| self.world.service.crashed_at([&home, device], point));
        for (index, chunk) in chunks.enumerate() {
            if interrupted && index > 0 {
                return Ok(());
            }
            let mut sent = chunk.map_err(|_| FAILED)?;
            if fault.as_deref() == Some("corrupt chunk") {
                sent.reverse();
            }
            let copies = if fault.as_deref() == Some("duplicate chunk") {
                2
            } else {
                1
            };
            for _ in 0..copies {
                match work::stage_chunk(&staging, &manifest, index, &sent) {
                    Ok(()) => {}
                    Err(ArtifactError::Integrity) => {
                        return self.world.refuse(&self.home, "integrity");
                    }
                    Err(_) => return Err(FAILED),
                }
            }
        }
        if self
            .world
            .service
            .crashed_at([&home, device], "before publish")
        {
            return Ok(());
        }
        let installed = work::install_artifact(&staging, &target, &manifest).map_err(|_| FAILED)?;
        if installed == Installed::Written {
            self.world.service.apply(&home, &format!("publish:{task}"));
        }
        if self
            .world
            .service
            .crashed_at([&home, device], "after publish")
        {
            return Ok(());
        }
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
