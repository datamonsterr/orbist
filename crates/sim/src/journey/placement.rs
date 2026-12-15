use std::collections::{BTreeMap, BTreeSet};

use orbist_domain::tasks::TaskId;
use orbist_engine::{
    execution::{self, Blocked, Launch, Machine, Need, Station, claim, rebalance, route},
    work,
};
use orbist_protocol::PeerIdentity;

use super::Unsupported;
use crate::{Sim, world::FAILED};

impl Sim {
    pub(super) fn sign_in(&mut self, device: &str, account: &str) {
        self.world
            .signed_in
            .insert((device.to_owned(), account.to_owned()));
    }

    pub(super) fn require_access(&mut self, task: &str, need: &str) -> bool {
        let need = match need.split_once(':') {
            Some(("account", account)) => Need::Account(account.to_owned()),
            Some((name, value)) if self.world.configured(name) => Need::Setting {
                name: name.to_owned(),
                value: value.to_owned(),
            },
            None if need == "secret" => Need::Capability(need.to_owned()),
            _ => return false,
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
        if self.interrupted(task, &["before order", "before admission"]) {
            return self.wait_to_launch(task, pinned);
        }
        let Some(refusal) = self.attempt_launch(task, pinned)? else {
            return Ok(());
        };
        self.wait_to_launch(task, pinned)?;
        self.world.refuse(&self.home, &refusal)
    }

    fn wait_to_launch(&mut self, task: &str, pinned: Option<&str>) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        execution::queue(&mut journal, task).map_err(|_| FAILED)?;
        if !self.world.waiting.iter().any(|(known, _)| known == task) {
            self.world
                .waiting
                .push((task.to_owned(), pinned.map(str::to_owned)));
        }
        Ok(())
    }

    pub(crate) fn drain(&mut self) -> Result<(), Unsupported> {
        for (task, pinned) in self.world.waiting.clone() {
            if self.attempt_launch(&task, pinned.as_deref())?.is_none() {
                self.world.waiting.retain(|(known, _)| *known != task);
            }
        }
        Ok(())
    }

    pub(super) fn fleet_view<'n>(
        &mut self,
        names: &'n [String],
    ) -> Result<Vec<(Machine<'n>, PeerIdentity, bool)>, Unsupported> {
        let mut fleet = Vec::new();
        let home = self.home.clone();
        for name in names.iter().filter(|name| **name != home) {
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
                applied: BTreeMap::new(),
                unsupported: BTreeSet::new(),
            };
            let peer = self.claimed(name)?;
            let online = self.world.running(name) && self.world.connected(name, &self.home);
            fleet.push((machine, peer, online));
        }
        Ok(fleet)
    }

    pub(super) fn rebalance_queued(&mut self) -> Result<(), Unsupported> {
        let names: Vec<String> = self.nodes.keys().cloned().collect();
        let fleet = self.fleet_view(&names)?;
        let stations: Vec<Station<'_>> = fleet
            .iter()
            .map(|(machine, peer, online)| Station {
                machine: machine.clone(),
                peer,
                online: *online,
            })
            .collect();
        let mut journal = self.world.journal(&self.world.home)?;
        let moved = rebalance(
            &mut journal,
            &mut self.coordinator,
            &stations,
            &mut self.world.small,
            self.now,
        )
        .map_err(|_| FAILED)?;
        for (task, routed) in moved {
            for (worker, order) in &mut self.world.orders {
                if order.attempt.task_id.0 == task {
                    worker.clone_from(&routed.machine);
                }
            }
        }
        Ok(())
    }

    fn attempt_launch(
        &mut self,
        task: &str,
        pinned: Option<&str>,
    ) -> Result<Option<String>, Unsupported> {
        if let Some(refused) = self.incompatible_target(task, pinned)? {
            return Ok(Some(refused));
        }
        let needs = self.world.needs.get(task).cloned().unwrap_or_default();
        let mut journal = self.world.journal(&self.world.home)?;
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
        let fleet = self.fleet_view(&names)?;
        let stations: Vec<Station<'_>> = fleet
            .iter()
            .map(|(machine, peer, online)| Station {
                machine: machine.clone(),
                peer,
                online: *online,
            })
            .collect();
        let request = Launch {
            task,
            needs: &needs,
            portable: &portable,
            pinned,
            now: self.now,
        };
        let routed = match route(
            &mut journal,
            &self.coordinator,
            &request,
            &stations,
            &mut self.world.small,
        ) {
            Ok(routed) => routed,
            Err(Blocked::Running) => return Ok(None),
            Err(Blocked::Journal(_)) => return Err(FAILED),
            Err(blocked) => {
                return Ok(Some(blocked.to_string()));
            }
        };
        let key = self.node_key(&routed.machine)?;
        let mut claimed = claim(task, &routed).map_err(|_| FAILED)?;
        match self.binding_changes(task, &routed)? {
            Ok(changes) => claimed.extend(changes),
            Err(refused) => return Ok(Some(refused)),
        }
        let order = work::assign_placed(
            &mut self.coordinator,
            &TaskId(task.to_owned()),
            &key,
            routed.borrowed.clone(),
            claimed,
        )
        .map_err(|_| FAILED)?;
        self.world.orders.push((routed.machine.clone(), order));
        self.note_peaks(&routed.machine)?;
        if self.interrupted(task, &["after admission", "lost receipt"]) {
            return Ok(None);
        }
        if self.interrupted(task, &["after launch"]) {
            self.start_bound(task, &routed.machine)?;
            return Ok(None);
        }
        self.start_bound(task, &routed.machine)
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
        let journal = self.world.journal(&self.world.home);
        let mut running: Vec<String> = Vec::new();
        for (worker, order) in &self.world.orders {
            let task = &order.attempt.task_id.0;
            let released = journal.as_ref().is_ok_and(|journal| {
                execution::routed(journal, task)
                    .is_ok_and(|held| held.is_some_and(|held| held.released))
            });
            if (device == self.home || worker == device) && !released && !running.contains(task) {
                running.push(task.clone());
            }
        }
        running
    }
}
