use orbist_domain::tasks::TaskId;
use orbist_engine::work::{self, SteerError};
use orbist_net::Transport;
use orbist_protocol::{NodeKey, PeerIdentity, STEERING, TailnetId};

use orbist_engine::execution::{Capacity, Preset, Telemetry, TelemetryReport};

use super::{Unsupported, execution};
use crate::{Sim, world::FAILED};

pub(crate) struct Unsent {
    device: String,
    task: TaskId,
    generation: u64,
    text: String,
}

impl Sim {
    pub(super) fn sender(&self, device: &str) -> Result<PeerIdentity, Unsupported> {
        if device == self.home {
            return Ok(self.coordinator.identity().clone());
        }
        let mut peer = self
            .nodes
            .get(device)
            .map(|node| node.transport.local_identity().clone())
            .ok_or(Unsupported("unknown device"))?;
        match self.world.faults.get(device).map(String::as_str) {
            Some("wrong pin") => peer.node_key = NodeKey("node-impostor".to_owned()),
            Some("foreign tailnet") => peer.tailnet_id = TailnetId("other".to_owned()),
            _ => {}
        }
        Ok(peer)
    }

    pub(super) fn settle_steer(
        &mut self,
        outcome: Result<(), SteerError>,
    ) -> Result<(), Unsupported> {
        match outcome {
            Ok(()) => Ok(()),
            Err(SteerError::Unavailable(_)) => Err(FAILED),
            Err(refusal) => self.world.refuse(&self.home, &refusal.to_string()),
        }
    }

    pub(super) fn steer(
        &mut self,
        device: &str,
        task: &str,
        text: &str,
    ) -> Result<(), Unsupported> {
        let task = TaskId(task.to_owned());
        let generation = work::generation(&self.coordinator, &task).map_err(|_| FAILED)?;
        if !self.world.connected(device, &self.home) {
            self.world.unsent.push(Unsent {
                device: device.to_owned(),
                task,
                generation,
                text: text.to_owned(),
            });
            return Ok(());
        }
        let sender = self.sender(device)?;
        let outcome = work::steer(&mut self.coordinator, &sender, &task, generation, text);
        self.settle_steer(outcome)
    }

    pub(super) fn resend(&mut self, device: &str) -> Result<bool, Unsupported> {
        let (unsent, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.world.unsent)
            .into_iter()
            .partition(|unsent| unsent.device == device);
        self.world.unsent = kept;
        let resent = !unsent.is_empty();
        for message in unsent {
            let sender = self.sender(device)?;
            let outcome = work::steer(
                &mut self.coordinator,
                &sender,
                &message.task,
                message.generation,
                &message.text,
            );
            self.settle_steer(outcome)?;
        }
        Ok(resent)
    }

    pub(super) fn switch_model(&mut self, task: &str) -> Result<(), Unsupported> {
        let outcome = work::switch_model(&mut self.coordinator, &TaskId(task.to_owned()));
        self.settle_steer(outcome)
    }

    pub(super) fn restrict_device(
        &mut self,
        device: &str,
        reason: &str,
    ) -> Result<(), Unsupported> {
        let key = self.node_key(device)?;
        match reason {
            "revoked" => self.coordinator.revoke(&key),
            "unsupported" => self.coordinator.withdraw_capability(&key, STEERING),
            "paused" => return self.pause_machine(device),
            "incompatible" => return self.doubt_machine(device),
            _ => return Err(Unsupported("device restriction")),
        }
        .map_err(|_| FAILED)
    }

    fn pause_machine(&mut self, device: &str) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        let paused = Capacity {
            preset: Preset::Paused,
            ..Capacity::default()
        };
        orbist_engine::execution::set_capacity(&mut journal, device, &paused).map_err(|_| FAILED)
    }

    fn doubt_machine(&mut self, device: &str) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        let peer = self.claimed(device)?;
        let report = TelemetryReport {
            protocol: orbist_engine::execution::TELEMETRY_PROTOCOL + 1,
            observed_at: self.now,
            telemetry: Telemetry::default(),
        };
        let refused = orbist_engine::execution::report_telemetry(
            &mut journal,
            &self.coordinator,
            &peer,
            &report,
            self.now,
        );
        refused.is_err().then_some(()).ok_or(FAILED)
    }

    pub(super) fn deliver_steering(&mut self, task: &str) -> Result<(), Unsupported> {
        let Some(worker) = self.world.assigned.get(task).cloned() else {
            return Err(Unsupported("unassigned task"));
        };
        let task = TaskId(task.to_owned());
        if !self.world.connected(&self.home, &worker) {
            return Ok(());
        }
        for mail in work::pending(&self.coordinator, &task).map_err(|_| FAILED)? {
            if self
                .world
                .service
                .crashed_at([&worker, &worker], "before delivery")
            {
                return Ok(());
            }
            let store = self.world.worker_store(&worker)?;
            let through = work::receive(store, &mail).map_err(|_| FAILED)?;
            if self
                .world
                .service
                .crashed_at([&worker, &worker], "after delivery")
            {
                return Ok(());
            }
            let outcome = work::acknowledge(&mut self.coordinator, &task, through);
            self.settle_steer(outcome)?;
        }
        Ok(())
    }

    pub(super) fn inbox(&self, device: &str, task: &str) -> Result<Vec<String>, Unsupported> {
        self.world.stored(device).map_or_else(
            || Ok(Vec::new()),
            |store| work::inbox(store, &TaskId(task.to_owned())).map_err(|_| FAILED),
        )
    }

    pub(super) fn queued_work(&self, device: &str) -> Result<Vec<String>, Unsupported> {
        let mut queued = execution::queued(&self.world, device)?;
        if device == self.home {
            for task in self.world.assigned.keys() {
                let mail =
                    work::pending(&self.coordinator, &TaskId(task.clone())).map_err(|_| FAILED)?;
                queued.extend(mail.into_iter().map(|mail| mail.text));
            }
        }
        Ok(queued)
    }
}
