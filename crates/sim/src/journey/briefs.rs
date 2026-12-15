use orbist_domain::{
    projects::{NavigationTarget, ProjectId},
    tasks::TaskId,
};
use orbist_engine::work::{self, Dispatch, Dispatched};
use orbist_net::Transport;
use orbist_protocol::{NodeKey, PROJECT_GRANTS};

use super::Unsupported;
use crate::{Sim, world::FAILED};

impl Sim {
    pub(super) fn node_key(&self, device: &str) -> Result<NodeKey, Unsupported> {
        self.nodes
            .get(device)
            .map(|node| node.transport.local_identity().node_key.clone())
            .ok_or(Unsupported("unknown device"))
    }

    pub(super) fn worker(&self) -> Result<String, Unsupported> {
        self.nodes
            .iter()
            .find(|(_, node)| {
                node.device
                    .as_ref()
                    .is_some_and(|device| device.role() == orbist_protocol::Role::Worker)
            })
            .map(|(name, _)| name.clone())
            .ok_or(Unsupported("no worker"))
    }

    fn project(&mut self, name: &str) -> Result<ProjectId, Unsupported> {
        match self.world.open_project(name) {
            NavigationTarget::Project(project) => Ok(project),
            NavigationTarget::Global => Err(Unsupported("global is not a project")),
        }
    }

    pub(super) fn create_project(&mut self, name: &str, summary: &str) -> Result<(), Unsupported> {
        let project = self.project(name)?;
        work::create_project(&mut self.coordinator, project, summary).map_err(|_| FAILED)
    }

    pub(super) fn restrict_project(&mut self, name: &str, reason: &str) -> Result<(), Unsupported> {
        let project = self.project(name)?;
        if reason == "destination changed" {
            work::retarget_project(&mut self.coordinator, project)
        } else {
            work::restrict_project(&mut self.coordinator, project, reason)
        }
        .map_err(|_| FAILED)
    }

    pub(super) fn brief(&mut self, device: &str) -> Result<(), Unsupported> {
        work::brief(&mut self.coordinator, device)
            .map(drop)
            .map_err(|_| FAILED)
    }

    pub(super) fn briefed(&self, device: &str) -> Result<Vec<String>, Unsupported> {
        Ok(work::last_brief(&self.coordinator, device)
            .map_err(|_| FAILED)?
            .into_iter()
            .flat_map(|brief| brief.projects)
            .map(|(project, summary)| {
                let name = self.world.name(NavigationTarget::Project(project));
                format!("{name}:{summary}")
            })
            .collect())
    }

    pub(super) fn grant_subject(
        &mut self,
        subject: &str,
        capability: &str,
    ) -> Result<(), Unsupported> {
        let target = self.world.target(subject);
        let known = self.world.name(target) == subject;
        let subject = if known {
            target.conversation().0
        } else {
            subject.to_owned()
        };
        work::grant(&mut self.coordinator, &subject, capability).map_err(|_| FAILED)
    }

    pub(super) fn dispatch(
        &mut self,
        device: &str,
        name: &str,
        task: &str,
    ) -> Result<(), Unsupported> {
        let project = self.project(name)?;
        let worker = self.worker()?;
        let key = self.node_key(&worker)?;
        let request = Dispatch {
            principal: device,
            project,
            task: TaskId(task.to_owned()),
            worker: &key,
        };
        match work::dispatch_task(&mut self.coordinator, &request).map_err(|_| FAILED)? {
            Dispatched::Launched(order) => {
                self.world.orders.push((worker, order));
                Ok(())
            }
            Dispatched::Held(hold) => self.world.refuse(&self.home, &hold.to_string()),
        }
    }

    pub(super) fn fault(&mut self, device: &str, fault: &str) -> Result<(), Unsupported> {
        match fault {
            "unsupported grants" => {
                let key = self.node_key(device)?;
                self.coordinator
                    .withdraw_capability(&key, PROJECT_GRANTS)
                    .map_err(|_| FAILED)
            }
            "lose fence ack" => Ok(()),
            "delay apply"
            | "duplicate chunk"
            | "corrupt chunk"
            | "full disk"
            | "incompatible worker"
            | "unsupported action"
            | "offline" => {
                self.world
                    .faults
                    .insert(device.to_owned(), fault.to_owned());
                Ok(())
            }
            "unsupported tool" => {
                self.world
                    .faults
                    .insert(device.to_owned(), fault.to_owned());
                let mut journal = self.world.journal(&self.world.home)?;
                orbist_engine::execution::record_unsupported(&mut journal, device, "tool")
                    .map_err(|_| FAILED)
            }
            _ => Err(Unsupported("fault")),
        }
    }
}
