use std::collections::BTreeMap;

use orbist_domain::recovery::EffectOutcome;
use orbist_fleet::{EffectError, ExternalService, effect, perform, reconcile};

use super::Unsupported;
use crate::world::{FAILED, World};

#[derive(Default)]
pub(crate) struct Service {
    applied: Vec<(String, String)>,
    crashes: BTreeMap<String, String>,
}

impl Service {
    pub(crate) fn crash_at(&mut self, device: &str, point: &str) {
        self.crashes.insert(device.to_owned(), point.to_owned());
    }

    pub(crate) fn recover(&mut self, device: &str) {
        self.crashes.remove(device);
    }

    pub(crate) fn effects(&self, viewer: &str) -> Vec<String> {
        self.applied
            .iter()
            .filter(|(caller, _)| viewer == "service" || caller == viewer)
            .map(|(_, effect)| effect.clone())
            .collect()
    }
}

struct Caller<'a> {
    service: &'a mut Service,
    device: &'a str,
    reachable: bool,
}

impl ExternalService for Caller<'_> {
    fn invoke(&mut self, effect: &str, _operation: &str) -> Option<String> {
        let crash = self.service.crashes.get(self.device).cloned();
        if !self.reachable || crash.as_deref() == Some("before effect") {
            return None;
        }
        self.service
            .applied
            .push((self.device.to_owned(), effect.to_owned()));
        (crash.as_deref() != Some("after effect")).then(|| "confirmed".to_owned())
    }

    fn reconcile(&mut self, effect: &str) -> (EffectOutcome, Option<String>) {
        if !self.reachable {
            (EffectOutcome::Uncertain, None)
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

fn caller<'a>(world: &'a mut World, device: &'a str) -> Caller<'a> {
    let reachable = world.connected(device, "service") && world.running("service");
    Caller {
        service: &mut world.service,
        device,
        reachable,
    }
}

pub(super) fn invoke(world: &mut World, device: &str, id: &str) -> Result<(), Unsupported> {
    let mut journal = world.journal(device)?;
    let outcome = perform(&mut journal, &mut caller(world, device), id, id);
    match outcome {
        Ok(result) => {
            if !world.service.crashes.contains_key(device) {
                world.report(device, id, &result);
            }
            Ok(())
        }
        Err(EffectError::Held | EffectError::Journal(_)) => Ok(()),
        Err(_) => Err(FAILED),
    }
}

pub(super) fn settle(world: &mut World, device: &str, id: &str) -> Result<(), Unsupported> {
    let mut journal = world.journal(device)?;
    match reconcile(&mut journal, &mut caller(world, device), id) {
        Ok(()) | Err(EffectError::Held | EffectError::Journal(_)) => Ok(()),
        Err(_) => Err(FAILED),
    }
}

pub(super) fn journaled(world: &World, device: &str, id: &str) -> Result<bool, Unsupported> {
    let journal = world.journal(device)?;
    Ok(effect(&journal, id).map_err(|_| FAILED)?.is_some())
}
