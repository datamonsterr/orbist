use std::collections::{BTreeMap, BTreeSet};

use orbist_domain::tasks::TaskId;
use orbist_engine::{
    execution::{self, Machine, Need, place},
    work,
};

use super::Unsupported;
use crate::{Sim, world::FAILED};

impl Sim {
    pub(super) fn sign_in(&mut self, device: &str, account: &str) {
        self.world
            .signed_in
            .insert((device.to_owned(), account.to_owned()));
    }

    pub(super) fn require_access(&mut self, task: &str, need: &str) -> bool {
        let need = match need.strip_prefix("account:") {
            Some(account) => Need::Account(account.to_owned()),
            None if need == "secret" => Need::Capability(need.to_owned()),
            None => return false,
        };
        self.world
            .needs
            .entry(task.to_owned())
            .or_default()
            .push(need);
        true
    }

    pub(super) fn needs_access(&self, task: &str) -> bool {
        self.world.needs.contains_key(task)
    }

    pub(super) fn launch(&mut self, task: &str, pinned: Option<&str>) -> Result<(), Unsupported> {
        let needs = self.world.needs.get(task).cloned().unwrap_or_default();
        let journal = self.world.journal(&self.world.home)?;
        let mut portable = BTreeSet::new();
        for need in &needs {
            if let Need::Account(account) = need {
                let kind = execution::setting(&journal, account).map_err(|_| FAILED)?;
                if kind.value.as_deref() == Some("portable") {
                    portable.insert(account.clone());
                }
            }
        }
        let names: Vec<String> = self.nodes.keys().cloned().collect();
        let mut machines = BTreeMap::new();
        for name in names.iter().filter(|name| **name != self.home) {
            let grants = work::grants(&self.coordinator, name).map_err(|_| FAILED)?;
            let machine = Machine {
                id: name.as_str(),
                grants: grants.into_iter().collect(),
                signed_in: self
                    .world
                    .signed_in
                    .iter()
                    .filter(|(device, _)| device == name)
                    .map(|(_, account)| account.clone())
                    .collect(),
            };
            machines.insert(name.as_str(), machine);
        }
        let placed = match place(task, &needs, &portable, &machines, pinned) {
            Ok(placed) => placed,
            Err(reason) => {
                let mut journal = self.world.journal(&self.world.home)?;
                execution::queue(&mut journal, task).map_err(|_| FAILED)?;
                return self.world.refuse(&self.home, &reason.to_string());
            }
        };
        let key = self.node_key(placed.id)?;
        let order = work::assign_placed(
            &mut self.coordinator,
            &TaskId(task.to_owned()),
            &key,
            placed.borrowed,
        )
        .map_err(|_| FAILED)?;
        self.world.orders.push((placed.id.to_owned(), order));
        Ok(())
    }

    pub(super) fn owners(&self, task: &str) -> Vec<String> {
        self.world
            .orders
            .iter()
            .filter(|(_, order)| order.attempt.task_id.0 == task)
            .map(|(worker, _)| worker.clone())
            .collect()
    }

    pub(super) fn running_on(&self, device: &str) -> Vec<String> {
        self.world
            .orders
            .iter()
            .filter(|(worker, _)| worker == device)
            .map(|(_, order)| order.attempt.task_id.0.clone())
            .collect()
    }
}
