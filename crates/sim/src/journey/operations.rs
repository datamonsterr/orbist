use std::collections::BTreeMap;

use orbist_policy::{Lifetime, Operation, Review};

use orbist_engine::execution::{self, Consent};

use super::Unsupported;
use crate::world::{FAILED, World};

#[derive(Default)]
pub(crate) struct Operations {
    changes: BTreeMap<String, Vec<String>>,
    modes: BTreeMap<String, String>,
}

impl Operations {
    pub(crate) fn mode(&self, effect: &str) -> Option<&str> {
        self.modes.get(effect).map(String::as_str)
    }

    fn operation(&self, effect: &str) -> Operation {
        let changes = self.changes.get(effect).map_or(&[][..], Vec::as_slice);
        let revision = |kind: &str| 1 + changes.iter().filter(|change| *change == kind).count();
        Operation {
            actor: "worker".to_owned(),
            project: "global".to_owned(),
            task: "t".to_owned(),
            attempt: "1".to_owned(),
            step: effect.to_owned(),
            pin: "node-worker".to_owned(),
            selection: "local".to_owned(),
            action: effect.to_owned(),
            command_revision: 1,
            inputs: BTreeMap::from([("input".to_owned(), revision("input").to_string())]),
            data_version: "1".to_owned(),
            scope: effect.to_owned(),
            destination: format!("target-{}", revision("target")),
            policy_revision: revision("policy") as u64,
            config_revision: 1,
            secrets: BTreeMap::new(),
        }
    }

    pub(crate) fn scope(&self, effect: &str, approved: String) -> Result<String, Unsupported> {
        if self.modes.contains_key(effect) {
            execution::scope_of(&self.operation(effect)).map_err(|_| FAILED)
        } else {
            Ok(approved)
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
        let current = self.operations.operation(effect);
        let lifetime = if mode == "always" {
            Lifetime::Always
        } else {
            Lifetime::Once
        };
        let grant = Review::of(current.clone())
            .approve(&current, lifetime)
            .map_err(|_| FAILED)?;
        self.operations
            .modes
            .insert(effect.to_owned(), mode.to_owned());
        let mut journal = self.journal(device)?;
        match execution::approve(&mut journal, effect, &grant) {
            Ok(()) | Err(orbist_fleet::ReplicaError::Unreplicated) => Ok(()),
            Err(_) => Err(FAILED),
        }
    }

    pub(super) fn mutate(&mut self, effect: &str, change: &str) {
        self.operations
            .changes
            .entry(effect.to_owned())
            .or_default()
            .push(change.to_owned());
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
