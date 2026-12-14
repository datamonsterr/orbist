use std::collections::BTreeMap;

use orbist_domain::recovery::EffectOutcome;
use orbist_engine::execution::{
    self, Authentication, ExternalService, ForgeError, ForgeHost, ForgeMethod, Request, Scrubber,
    connect_forge, forge_identity, publish,
};
use orbist_policy::{Operation, Permission};

use super::{Action, Unsupported, execution::Service, operations};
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
            Action::Release(step @ ("pr" | "merge" | "deploy" | "notify"), revision) => {
                self.world
                    .releases
                    .insert(step.to_owned(), (device.to_owned(), revision.to_owned()));
                (step.to_owned(), revision.to_owned())
            }
            Action::Replay(step) | Action::Reconcile(step) => {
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
            Ok(_) | Err(ForgeError::Held) => Ok(()),
            Err(
                error @ (ForgeError::WrongPin
                | ForgeError::ForeignTailnet
                | ForgeError::Unidentified
                | ForgeError::Ungranted),
            ) => self.world.refuse(device, &error.to_string()),
            Err(ForgeError::Refused(_) | ForgeError::Journal(_)) => Err(FAILED),
        }
    }
}
