use orbist_domain::tasks::TaskId;
use orbist_engine::work::{self, Link, NoticeState, ReplyError};
use orbist_protocol::{NodeKey, TailnetId};

use super::Unsupported;
use crate::{Sim, world::FAILED};

impl Sim {
    pub(super) fn start(
        &mut self,
        device: &str,
        task: &str,
        worker: &str,
    ) -> Result<(), Unsupported> {
        if worker != device {
            let key = self.node_key(worker)?;
            let mut local;
            let home = if device == self.home && !self.world.deposed(device) {
                &mut self.coordinator
            } else {
                let node = self.nodes.get(device).ok_or(FAILED)?;
                local = crate::replica_coordinator(&node.transport, &self.world)?;
                &mut local
            };
            match work::start_task(home, &TaskId(task.to_owned()), &key) {
                Ok(()) => {}
                Err(orbist_fleet::ReplicaError::NotLeader) => {
                    self.world
                        .refusals
                        .entry(device.to_owned())
                        .or_default()
                        .push("fenced".to_owned());
                    return Ok(());
                }
                Err(_) => return Err(FAILED),
            }
        }
        self.world
            .assigned
            .insert(task.to_owned(), worker.to_owned());
        Ok(())
    }

    pub(super) fn publish(&mut self, device: &str, id: &str) {
        let mut origin = self.coordinator.identity().clone();
        match self.world.faults.get(device).map(String::as_str) {
            Some("wrong pin") => origin.node_key = NodeKey("node-impostor".to_owned()),
            Some("foreign tailnet") => origin.tailnet_id = TailnetId("other".to_owned()),
            _ => {}
        }
        let _foreign = work::publish(&mut self.coordinator, &origin, id).is_err();
    }

    pub(super) fn settle_notice(&mut self, id: &str, event: &str) -> Result<bool, Unsupported> {
        if work::notice_state(&self.coordinator, id)
            .map_err(|_| FAILED)?
            .is_none()
        {
            return Ok(false);
        }
        let state = match event {
            "resolved" => NoticeState::Answered,
            _ => NoticeState::Removed,
        };
        work::settle_notice(&mut self.coordinator, id, state).map_err(|_| FAILED)?;
        Ok(true)
    }

    pub(super) fn follow(
        &mut self,
        device: &str,
        tab: &str,
        task: &str,
        notice: &str,
    ) -> Result<(), Unsupported> {
        let link = Link {
            target: self.world.open_project(tab),
            task,
            notice,
        };
        work::follow(&mut self.coordinator, device, &link).map_err(|_| FAILED)
    }

    pub(super) fn back(&mut self, device: &str) -> Result<(), Unsupported> {
        work::back(&mut self.coordinator, device).map_err(|_| FAILED)
    }

    pub(super) fn block(&mut self, task: &str, question: &str) -> Result<(), Unsupported> {
        work::block(&mut self.coordinator, task, question).map_err(|_| FAILED)
    }

    pub(super) fn reply(&mut self, task: &str, question: &str) -> Result<(), Unsupported> {
        match work::reply(&mut self.coordinator, task, question) {
            Ok(()) => Ok(()),
            Err(ReplyError::Refused(_)) => Err(FAILED),
            Err(refusal) => self.world.refuse(&self.home, &refusal.to_string()),
        }
    }

    pub(super) fn resumed(&self, task: &str) -> Result<Vec<String>, Unsupported> {
        work::resumed(&self.coordinator, task).map_err(|_| FAILED)
    }

    pub(super) fn blocked(&self, task: &str) -> Result<Vec<String>, Unsupported> {
        work::blocked(&self.coordinator, task).map_err(|_| FAILED)
    }

    pub(super) fn noticed(&self, device: &str) -> Result<Vec<String>, Unsupported> {
        Ok(work::notice(&self.coordinator, device)
            .map_err(|_| FAILED)?
            .into_iter()
            .collect())
    }
}
