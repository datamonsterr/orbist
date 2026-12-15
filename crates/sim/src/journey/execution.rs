use std::collections::BTreeMap;

use orbist_domain::recovery::EffectOutcome;
use orbist_engine::execution::{
    self, Admission, EffectError, ExternalService, Refused, Request, SystemInstall, effect,
    reconcile,
};
use orbist_fleet::{Coordinator, Installer, OrderError, expire};
use orbist_policy::Permission;
use orbist_protocol::NodeKey;

use super::{Unsupported, operations, settings::Machine};
use crate::world::{FAILED, World};

const INSTALL: &str = "install";
pub(super) const TOOLCHAIN: &str = "toolchain";

#[derive(Default)]
pub(crate) struct Service {
    applied: Vec<(String, String)>,
    crashes: BTreeMap<String, String>,
}

impl Service {
    pub(crate) fn crash_at(&mut self, device: &str, point: &str) {
        self.crashes.insert(device.to_owned(), point.to_owned());
    }

    pub(super) fn apply(&mut self, device: &str, effect: &str) {
        self.applied.push((device.to_owned(), effect.to_owned()));
    }

    pub(crate) fn recover(&mut self, device: &str) {
        self.crashes.remove(device);
    }

    pub(crate) fn crashed_at(&self, devices: [&str; 2], point: &str) -> bool {
        devices
            .iter()
            .any(|device| self.crashes.get(*device).is_some_and(|at| at == point))
    }

    pub(super) fn done(&self, effect: &str) -> bool {
        self.applied.iter().any(|(_, done)| done == effect)
    }

    pub(crate) fn effects(&self, viewer: &str, home: &str) -> Vec<String> {
        self.applied
            .iter()
            .filter(|(caller, _)| {
                viewer == "service" || viewer == "forge" || viewer == home || caller == viewer
            })
            .map(|(_, effect)| effect.clone())
            .collect()
    }
}

pub(super) struct Caller<'a> {
    service: &'a mut Service,
    device: &'a str,
    writer: &'a str,
    reachable: bool,
    machine: &'a mut Machine,
}

impl ExternalService for Caller<'_> {
    fn invoke(&mut self, effect: &str, operation: &str) -> Option<String> {
        let devices = [self.device, self.writer];
        if !self.reachable || self.service.crashed_at(devices, "before effect") {
            return None;
        }
        self.service
            .applied
            .push((self.device.to_owned(), effect.to_owned()));
        if effect == INSTALL {
            let installed = system(self.machine).invoke(effect, operation);
            let replied = !self.service.crashed_at(devices, "after install");
            return installed.filter(|_| replied);
        }
        (!self.service.crashed_at(devices, "after effect")).then(|| "confirmed".to_owned())
    }

    fn reconcile(&mut self, effect: &str) -> (EffectOutcome, Option<String>) {
        if !self.reachable {
            (EffectOutcome::Uncertain, None)
        } else if effect == INSTALL {
            system(self.machine).reconcile(effect)
        } else if self.service.applied.iter().any(|(_, done)| done == effect) {
            (
                EffectOutcome::ConfirmedSuccess,
                Some("confirmed".to_owned()),
            )
        } else {
            (EffectOutcome::ConfirmedNotApplied, None)
        }
    }
}

pub(super) fn caller<'a>(world: &'a mut World, device: &'a str, writer: &'a str) -> Caller<'a> {
    let reachable = world.connected(device, "service") && world.running("service");
    Caller {
        service: &mut world.service,
        device,
        writer,
        reachable,
        machine: world.machines.entry(device.to_owned()).or_default(),
    }
}

fn system(machine: &mut Machine) -> SystemInstall<'_, Machine> {
    SystemInstall {
        installer: machine,
        name: TOOLCHAIN,
        version: "v2",
    }
}

pub(super) fn invoke(
    world: &mut World,
    home: &Coordinator,
    device: &str,
    task: &str,
    id: &str,
) -> Result<(), Unsupported> {
    let writer = world.writer(device)?;
    let mut journal = world.journal(device)?;
    let _unavailable = execution::queue(&mut journal, id).is_err();
    if !world.connected(device, &writer) {
        return Ok(());
    }
    let permission = if world.gated.contains(id) {
        Permission::Ask
    } else {
        Permission::Allow
    };
    operations::tolerated(&execution::permit(&mut journal, id, permission))?;
    let revision = execution::policy_revision(&journal, id).map_err(|_| FAILED)?;
    let mut peer = world.peers.get(device).cloned().ok_or(FAILED)?;
    world.operations.pin(id, &peer.node_key.0);
    let operation = world.operations.operation(id, revision);
    if world.unverifiable.contains(id) {
        peer.node_key = NodeKey("node-unverified".to_owned());
    }
    let request = Request {
        effect: id,
        operation: &operation,
        peer: &peer,
        now: world.now,
    };
    let result = match execution::commit(&mut journal, home, &request) {
        Ok(Admission::Recorded(result)) => result,
        Ok(Admission::Invoke(committed)) => {
            if world
                .service
                .crashed_at([device, &writer], "after consumption")
            {
                return Ok(());
            }
            let mut service = caller(world, device, &writer);
            match execution::invoke(&mut journal, &mut service, committed) {
                Ok(result) => result,
                Err(EffectError::Held | EffectError::Journal(_)) => return Ok(()),
                Err(_) => return Err(FAILED),
            }
        }
        Err(Refused::Unverifiable) => return world.refuse(device, "unverifiable"),
        Err(Refused::Pin) => return world.refuse(device, "wrong pin"),
        Err(Refused::Consent(outcome)) => {
            return execution::hold(&mut journal, task, id, &operation, outcome)
                .map_err(|_| FAILED);
        }
        Err(Refused::Order(refusal)) => {
            if matches!(refusal, OrderError::OutOfScope) {
                world.prompts.push(id.to_owned());
            }
            return match refusal {
                OrderError::Unknown => Ok(()),
                refusal => world.settle_order(device, &Err(refusal)),
            };
        }
        Err(Refused::Effect(EffectError::Held) | Refused::Journal(_)) => return Ok(()),
        Err(_) => return Err(FAILED),
    };
    if !world.service.crashes.contains_key(device) {
        world.report(device, id, &result);
    }
    Ok(())
}

pub(super) fn settle(world: &mut World, device: &str, id: &str) -> Result<(), Unsupported> {
    let writer = world.writer(device)?;
    let mut journal = world.journal(device)?;
    let mut service = caller(world, device, &writer);
    match reconcile(&mut journal, &mut service, id) {
        Ok(()) | Err(EffectError::Held | EffectError::Journal(_)) => Ok(()),
        Err(_) => Err(FAILED),
    }
}

pub(super) fn journaled(world: &World, device: &str, id: &str) -> Result<bool, Unsupported> {
    let journal = world.journal(device)?;
    Ok(effect(&journal, id).map_err(|_| FAILED)?.is_some())
}

pub(super) fn queued(world: &World, device: &str) -> Result<Vec<String>, Unsupported> {
    execution::queued(&world.journal(device)?).map_err(|_| FAILED)
}

pub(super) fn restrict(
    world: &mut World,
    device: &str,
    id: &str,
    change: &str,
) -> Result<(), Unsupported> {
    if !world.gated.contains(id) {
        return Err(Unsupported("restriction"));
    }
    match change {
        "revoked" => world.withdraw(device, id),
        "expired" => expire(&mut world.journal(device)?, id, 0).map_err(|_| FAILED),
        "unverifiable" => {
            world.unverifiable.insert(id.to_owned());
            Ok(())
        }
        _ => Err(Unsupported("restriction")),
    }
}

impl World {
    pub(super) fn version(&self, device: &str) -> Vec<String> {
        self.machines
            .get(device)
            .and_then(|machine| machine.installed(TOOLCHAIN))
            .into_iter()
            .collect()
    }
}
