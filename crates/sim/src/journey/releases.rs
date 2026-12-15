use std::collections::BTreeMap;

use orbist_domain::{recovery::EffectOutcome, tasks::TaskId};
use orbist_engine::execution::{
    self, Authentication, ExternalService, ForgeError, ForgeHost, ForgeMethod, Request, Scrubber,
    connect_forge, forge_identity, publish,
};
use orbist_engine::work;
use orbist_policy::{Operation, Permission};

use super::{Action, Record, Unsupported, execution::Service, operations};
use crate::{Sim, world::FAILED};

const FORGE: &str = "forge";
const IDENTITY: &str = "sim-forge-identity";

struct Login;

impl ForgeHost for Login {
    fn authenticate(&mut self, _method: ForgeMethod) -> Authentication {
        Authentication::Identity(IDENTITY.to_owned())
    }
}

struct Remote<'a> {
    service: &'a mut Service,
    device: &'a str,
    delivery: String,
    reachable: bool,
}

impl ExternalService for Remote<'_> {
    fn invoke(&mut self, _effect: &str, _operation: &str) -> Option<String> {
        if !self.reachable || self.service.crashed_at([self.device; 2], "after intent") {
            return None;
        }
        self.service.apply(self.device, &self.delivery);
        (!self.service.crashed_at([self.device; 2], "after effect")).then(|| self.delivery.clone())
    }

    fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
        if !self.reachable {
            (EffectOutcome::Uncertain, None)
        } else if self.service.done(&self.delivery) {
            (EffectOutcome::ConfirmedSuccess, Some(self.delivery.clone()))
        } else {
            (EffectOutcome::ConfirmedNotApplied, None)
        }
    }
}

impl Sim {
    pub(super) fn release_step(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        let (step, revision) = match action {
            Action::Release(_, task) if self.held(task)? => return Ok(true),
            Action::Release(step @ ("pr" | "merge" | "deploy" | "notify"), revision) => {
                self.world
                    .releases
                    .insert(step.to_owned(), (device.to_owned(), revision.to_owned()));
                (step.to_owned(), revision.to_owned())
            }
            Action::Replay(step) | Action::Reconcile(step) => {
                let step = step.split_once(':').map_or(step, |(step, _)| step);
                let Some((_, revision)) = self.world.releases.get(step) else {
                    return Ok(false);
                };
                (step.to_owned(), revision.clone())
            }
            _ => return Ok(false),
        };
        self.ship(device, &step, &revision)?;
        Ok(true)
    }

    fn tracked(&self, revision: &str) -> Option<TaskId> {
        self.world.changes.get(revision).cloned().map(TaskId)
    }

    pub(super) fn change(&mut self, device: &str, action: Action<'_>) -> Result<bool, Unsupported> {
        match action {
            Action::Edit(name, revision)
                if self.assigned_task(device).is_none()
                    && !work::grants(&self.coordinator, name)
                        .map_err(|_| FAILED)?
                        .is_empty() =>
            {
                let task = TaskId(name.to_owned());
                work::propose_head(&mut self.coordinator, &task, device, revision)
                    .map_err(|_| FAILED)?;
                self.world
                    .changes
                    .insert(revision.to_owned(), name.to_owned());
            }
            Action::Check(revision, outcome) => {
                let Some(task) = self.tracked(revision) else {
                    return Ok(false);
                };
                let passed = outcome == "passed";
                work::record_verification(&mut self.coordinator, &task, revision, passed)
                    .map_err(|_| FAILED)?;
            }
            Action::Review(revision, verdict) => {
                let task = self.tracked(revision).ok_or(Unsupported("review"))?;
                let approved = verdict == "approved";
                work::record_review(&mut self.coordinator, &task, device, revision, approved)
                    .map_err(|_| FAILED)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn delivered(&self, record: Record<'_>) -> Option<Result<Vec<String>, Unsupported>> {
        let Record::Evidence(revision) = record else {
            return None;
        };
        let task = self.tracked(revision)?;
        Some(work::delivery_evidence(&self.coordinator, &task, revision).map_err(|_| FAILED))
    }

    fn ship(&mut self, device: &str, step: &str, revision: &str) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        if self.world.service.crashed_at([device; 2], "before intent") {
            return execution::queue(&mut journal, step).map_err(|_| FAILED);
        }
        operations::tolerated(&execution::permit(&mut journal, step, Permission::Allow))?;
        if forge_identity(&journal).map_err(|_| FAILED)?.is_none() {
            let scrubber = Scrubber::new([]).map_err(|_| FAILED)?;
            connect_forge(&mut journal, &mut Login, &scrubber, ForgeMethod::Cli)
                .map_err(|_| FAILED)?;
        }
        let peer = self.claimed(device)?;
        let operation = Operation {
            actor: device.to_owned(),
            project: "app".to_owned(),
            task: "app".to_owned(),
            attempt: "1".to_owned(),
            step: step.to_owned(),
            pin: peer.node_key.0.clone(),
            selection: IDENTITY.to_owned(),
            action: step.to_owned(),
            command_revision: 1,
            inputs: BTreeMap::from([("revision".to_owned(), revision.to_owned())]),
            data_version: revision.to_owned(),
            scope: step.to_owned(),
            destination: FORGE.to_owned(),
            policy_revision: execution::policy_revision(&journal, step).map_err(|_| FAILED)?,
            config_revision: 1,
            secrets: BTreeMap::new(),
        };
        let request = Request {
            effect: step,
            operation: &operation,
            peer: &peer,
            now: self.now,
        };
        let reachable = self.world.connected(device, FORGE) && self.world.running(FORGE);
        let mut forge = Remote {
            service: &mut self.world.service,
            device,
            delivery: format!("{step}:{revision}"),
            reachable,
        };
        match publish(&mut journal, &self.coordinator, &mut forge, &request) {
            Ok(_) | Err(ForgeError::Held | ForgeError::Ungranted | ForgeError::Unready) => Ok(()),
            Err(
                error @ (ForgeError::WrongPin
                | ForgeError::ForeignTailnet
                | ForgeError::Unidentified),
            ) => self.world.refuse(device, &error.to_string()),
            Err(ForgeError::Refused(_) | ForgeError::Journal(_)) => Err(FAILED),
        }
    }
}
