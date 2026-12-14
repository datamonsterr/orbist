use std::collections::{BTreeMap, BTreeSet};

use orbist_engine::execution;
use orbist_fleet::{Applied, Installer, applied_settings, apply_setting};
use orbist_store::Store;

use super::Unsupported;
use crate::world::{FAILED, Scratch, World};

#[derive(Default)]
pub(crate) struct Machine(BTreeMap<String, String>);

impl Installer for Machine {
    fn installed(&self, name: &str) -> Option<String> {
        self.0.get(name).cloned()
    }

    fn install(&mut self, name: &str, value: &str) {
        self.0.insert(name.to_owned(), value.to_owned());
    }
}

struct Worker {
    store: Store,
    machine: Machine,
    _directory: Scratch,
}

#[derive(Default)]
pub(crate) struct Settings {
    names: BTreeSet<String>,
    workers: BTreeMap<String, Worker>,
    receipts: Vec<Applied>,
}

impl Settings {
    fn worker(&mut self, device: &str) -> Result<&mut Worker, Unsupported> {
        if !self.workers.contains_key(device) {
            let directory = Scratch::new()?;
            let store = Store::open(&directory.path().join("settings.redb")).map_err(|_| FAILED)?;
            let worker = Worker {
                store,
                machine: Machine::default(),
                _directory: directory,
            };
            self.workers.insert(device.to_owned(), worker);
        }
        self.workers.get_mut(device).ok_or(FAILED)
    }
}

impl World {
    pub(super) fn configure(
        &mut self,
        device: &str,
        name: &str,
        value: &str,
    ) -> Result<(), Unsupported> {
        let mut journal = self.journal(device)?;
        let seen = execution::setting(&journal, name)
            .map_err(|_| FAILED)?
            .applied_revision();
        execution::edit_setting(&mut journal, name, seen, value).map_err(|_| FAILED)?;
        self.settings.names.insert(name.to_owned());
        Ok(())
    }

    pub(super) fn resolve_setting(
        &mut self,
        device: &str,
        name: &str,
        value: &str,
    ) -> Result<(), Unsupported> {
        let mut journal = self.journal(device)?;
        execution::resolve_setting(&mut journal, name, value).map_err(|_| FAILED)
    }

    pub(crate) fn apply_settings(&mut self, device: &str) -> Result<(), Unsupported> {
        let names: Vec<String> = self.settings.names.iter().cloned().collect();
        for name in names {
            let mut journal = self.journal(&self.home)?;
            let Some(wanted) = execution::pending_setting(&journal, &name).map_err(|_| FAILED)?
            else {
                continue;
            };
            let fault = self.faults.get(device).map(String::as_str);
            if fault == Some("delay apply") || fault.is_some_and(|known| known.ends_with(&name)) {
                continue;
            }
            let worker = self.settings.worker(device)?;
            let receipt = apply_setting(&mut worker.store, &mut worker.machine, &wanted)
                .map_err(|_| FAILED)?;
            execution::acknowledge_setting(&mut journal, &receipt).map_err(|_| FAILED)?;
            execution::record_applied(&mut journal, device, &receipt).map_err(|_| FAILED)?;
            self.settings.receipts.push(receipt);
        }
        Ok(())
    }

    pub(crate) fn configured(&self, name: &str) -> bool {
        self.settings.names.contains(name)
    }

    pub(super) fn pending_settings(&self) -> Result<Vec<String>, Unsupported> {
        let journal = self.journal(&self.home)?;
        let mut pending = Vec::new();
        for name in &self.settings.names {
            let due = execution::pending_setting(&journal, name).map_err(|_| FAILED)?;
            pending.extend(due.map(|wanted| format!("{name}:{}", wanted.value)));
        }
        Ok(pending)
    }

    pub(super) fn replay_receipt(&mut self, value: &str) -> Result<(), Unsupported> {
        let receipt = self
            .settings
            .receipts
            .iter()
            .find(|receipt| receipt.value == value)
            .cloned()
            .ok_or(Unsupported("no such receipt"))?;
        let mut journal = self.journal(&self.home)?;
        execution::acknowledge_setting(&mut journal, &receipt).map_err(|_| FAILED)
    }

    pub(super) fn applied(&self, device: &str, name: &str) -> Result<Vec<String>, Unsupported> {
        if device == self.home {
            let setting = execution::setting(&self.journal(device)?, name).map_err(|_| FAILED)?;
            return Ok(setting
                .applied
                .map(|applied| applied.value)
                .into_iter()
                .collect());
        }
        let Some(worker) = self.settings.workers.get(device) else {
            return Ok(Vec::new());
        };
        Ok(applied_settings(&worker.store)
            .map_err(|_| FAILED)?
            .into_iter()
            .filter(|applied| applied.name == name)
            .map(|applied| applied.value)
            .collect())
    }

    pub(super) fn conflicts(&self, device: &str, name: &str) -> Result<Vec<String>, Unsupported> {
        Ok(execution::setting(&self.journal(device)?, name)
            .map_err(|_| FAILED)?
            .conflicts)
    }
}

impl World {
    pub(crate) fn worker_store(&mut self, device: &str) -> Result<&mut Store, Unsupported> {
        Ok(&mut self.settings.worker(device)?.store)
    }

    pub(crate) fn stored(&self, device: &str) -> Option<&Store> {
        self.settings
            .workers
            .get(device)
            .map(|worker| &worker.store)
    }
}
