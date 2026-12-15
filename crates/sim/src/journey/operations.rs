use std::collections::BTreeMap;

use orbist_engine::execution::{self, Consent};
use orbist_fleet::ReplicaError;
use orbist_policy::{Lifetime, Operation, Permission, Review};

use super::Unsupported;
use crate::world::{FAILED, World};

#[derive(Default)]
pub(crate) struct Operations {
    changes: BTreeMap<String, Vec<String>>,
    modes: BTreeMap<String, String>,
    pins: BTreeMap<String, String>,
}

impl Operations {
    pub(crate) fn mode(&self, effect: &str) -> Option<&str> {
        self.modes.get(effect).map(String::as_str)
    }

    pub(crate) fn pin(&mut self, effect: &str, executor: &str) {
        self.pins
            .entry(effect.to_owned())
            .or_insert_with(|| executor.to_owned());
    }

    pub(crate) fn operation(&self, effect: &str, policy_revision: u64) -> Operation {
        let changes = self.changes.get(effect).map_or(&[][..], Vec::as_slice);
        let revision = |kind: &str| 1 + changes.iter().filter(|change| *change == kind).count();
        Operation {
            actor: "worker".to_owned(),
            project: "global".to_owned(),
            task: "t".to_owned(),
            attempt: "1".to_owned(),
            step: effect.to_owned(),
            pin: self.pins.get(effect).cloned().unwrap_or_default(),
            selection: "local".to_owned(),
            action: effect.to_owned(),
            command_revision: 1,
            inputs: BTreeMap::from([("input".to_owned(), revision("input").to_string())]),
            data_version: "1".to_owned(),
            scope: effect.to_owned(),
            destination: format!("target-{}", revision("target")),
            policy_revision,
            config_revision: 1,
            secrets: BTreeMap::new(),
        }
    }
}

impl World {
    pub(super) fn approve(
        &mut self,
        device: &str,
        effect: &str,
        mode: &str,
    ) -> Result<(), Unsupported> {
        let lifetime = if mode == "always" {
            Lifetime::Always
        } else {
            Lifetime::Once
        };
        let mut journal = self.journal(device)?;
        tolerated(&execution::permit(&mut journal, effect, Permission::Ask))?;
        let revision = execution::policy_revision(&journal, effect).map_err(|_| FAILED)?;
        let executor = ["worker", "left"]
            .iter()
            .find_map(|name| self.peers.get(*name))
            .or_else(|| self.peers.get(&self.home))
            .map(|peer| peer.node_key.0.clone())
            .ok_or(FAILED)?;
        self.operations.pin(effect, &executor);
        let mut current = self.operations.operation(effect, revision);
        if let Some(selected) = execution::selection(&journal, effect).map_err(|_| FAILED)? {
            selected
                .bind_operation(&mut current, effect)
                .map_err(|_| FAILED)?;
        }
        let grant = Review::of(current.clone())
            .approve(&current, lifetime)
            .map_err(|_| FAILED)?;
        self.operations
            .modes
            .insert(effect.to_owned(), mode.to_owned());
        tolerated(&execution::approve(&mut journal, effect, &grant))
    }

    pub(super) fn mutate(
        &mut self,
        device: &str,
        effect: &str,
        change: &str,
    ) -> Result<(), Unsupported> {
        if change == "policy" {
            let mut journal = self.journal(device)?;
            tolerated(&execution::revise_policy(&mut journal, effect).map(drop))?;
        }
        self.operations
            .changes
            .entry(effect.to_owned())
            .or_default()
            .push(change.to_owned());
        Ok(())
    }

    pub(super) fn withhold(
        &mut self,
        device: &str,
        effect: &str,
        outcome: Consent,
    ) -> Result<(), Unsupported> {
        self.gated.insert(effect.to_owned());
        execution::withhold(&mut self.journal(device)?, effect, outcome).map_err(|_| FAILED)
    }
}

pub(super) fn tolerated(written: &Result<(), ReplicaError>) -> Result<(), Unsupported> {
    match written {
        Ok(()) | Err(ReplicaError::Unreplicated) => Ok(()),
        Err(_) => Err(FAILED),
    }
}

pub(super) fn consent(reason: &str) -> Option<Consent> {
    [
        Consent::Withheld,
        Consent::Denied,
        Consent::Timeout,
        Consent::Unavailable,
    ]
    .into_iter()
    .find(|consent| consent.to_string() == reason)
}
