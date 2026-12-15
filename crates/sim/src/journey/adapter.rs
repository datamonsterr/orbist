use orbist_engine::execution::{
    self, Adapter, BindError, Binding, Found, Offer, Receipt, Routed, binding_trail, compatible,
    intend, selection, setting,
};
use orbist_fleet::OrderError;
use orbist_store::Change;

use super::{Action, Unsupported};
use crate::{Sim, world::FAILED};

struct Remote<'a> {
    offer: Offer,
    launches: &'a mut Vec<Binding>,
    reachable: bool,
    receipt_lost: bool,
}

impl Adapter for Remote<'_> {
    fn offer(&mut self, _machine: &str) -> Option<Offer> {
        Some(self.offer.clone())
    }

    fn launch(&mut self, binding: &Binding) -> Option<Receipt> {
        self.launches.push(binding.clone());
        (!self.receipt_lost).then(|| self.receipt(binding))
    }

    fn find(&mut self, binding: &Binding) -> Found {
        if !self.reachable {
            Found::Unknown
        } else if self.launches.contains(binding) {
            Found::Launched(self.receipt(binding))
        } else {
            Found::Absent
        }
    }
}

impl Remote<'_> {
    fn receipt(&self, binding: &Binding) -> Receipt {
        Receipt {
            binding: binding.clone(),
            peer: self.offer.peer.clone(),
        }
    }
}

fn refusal(error: BindError) -> Result<String, Unsupported> {
    match error {
        BindError::Journal(_) => Err(FAILED),
        other => Ok(other.to_string()),
    }
}

impl Sim {
    fn adapts(&self, task: &str) -> Result<bool, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let adapter = setting(&journal, "adapter").map_err(|_| FAILED)?;
        Ok(adapter.value.as_deref() == Some("SO")
            || self.native_driver()?.is_some()
            || selection(&journal, task).map_err(|_| FAILED)?.is_some())
    }

    fn offered(&mut self, machine: &str) -> Result<Offer, Unsupported> {
        Ok(Offer {
            binds_selection: self.world.faults.get(machine).map(String::as_str)
                != Some("no binding"),
            peer: self.claimed(machine)?,
        })
    }

    fn incompatible(&mut self, machine: &str) -> Result<Option<String>, Unsupported> {
        let offer = self.offered(machine)?;
        match compatible(&self.coordinator, Some(&offer)) {
            Ok(()) => Ok(None),
            Err(error) => refusal(error).map(Some),
        }
    }

    pub(super) fn incompatible_target(
        &mut self,
        task: &str,
        pinned: Option<&str>,
    ) -> Result<Option<String>, Unsupported> {
        if !self.adapts(task)? {
            return Ok(None);
        }
        let journal = self.world.journal(&self.world.home)?;
        let chosen = selection(&journal, task).map_err(|_| FAILED)?;
        match chosen
            .map(|chosen| chosen.machine)
            .or(pinned.map(str::to_owned))
        {
            Some(machine) => self.incompatible(&machine),
            None => Ok(None),
        }
    }

    pub(super) fn binding_changes(
        &mut self,
        task: &str,
        routed: &Routed,
    ) -> Result<Result<Vec<Change>, String>, Unsupported> {
        if !self.adapts(task)? {
            return Ok(Ok(Vec::new()));
        }
        if let Some(refused) = self.incompatible(&routed.machine)? {
            return Ok(Err(refused));
        }
        let (Some(account), Some(model)) = (&routed.account, &routed.model) else {
            return Ok(Err(BindError::NoBinding.to_string()));
        };
        let binding = Binding {
            task: task.to_owned(),
            attempt: "1".to_owned(),
            machine: routed.machine.clone(),
            account: account.clone(),
            model: model.name.clone(),
        };
        let journal = self.world.journal(&self.world.home)?;
        match intend(&journal, &binding, self.now) {
            Ok(changes) => Ok(Ok(changes)),
            Err(error @ BindError::Approval(OrderError::OutOfScope)) => {
                self.world.prompts.push(task.to_owned());
                refusal(error).map(Err)
            }
            Err(error) => refusal(error).map(Err),
        }
    }

    pub(super) fn start_bound(
        &mut self,
        task: &str,
        machine: &str,
    ) -> Result<Option<String>, Unsupported> {
        if !self.adapts(task)? {
            return Ok(None);
        }
        let offer = self.offered(machine)?;
        let mut journal = self.world.journal(&self.world.home)?;
        let mut remote = Remote {
            offer,
            reachable: self.world.connected(&self.home, machine) && self.world.running(machine),
            receipt_lost: self
                .world
                .service
                .crashed_at([&self.home; 2], "after launch"),
            launches: &mut self.world.adapter_launches,
        };
        match execution::start(&mut journal, &self.coordinator, &mut remote, task) {
            Ok(()) => Ok(None),
            Err(error) => refusal(error).map(Some),
        }
    }

    pub(super) fn interrupted(&mut self, task: &str, points: &[&str]) -> bool {
        let hit = points
            .iter()
            .any(|point| self.world.service.crashed_at([&self.home; 2], point));
        if hit {
            self.world.interrupted.insert(task.to_owned());
        }
        hit
    }

    pub(super) fn recover_launch(&mut self, action: Action<'_>) -> Result<bool, Unsupported> {
        let (Action::Reconcile(task) | Action::Replay(task)) = action else {
            return Ok(false);
        };
        if !self.world.interrupted.contains(task) {
            return Ok(false);
        }
        let placed = self
            .world
            .orders
            .iter()
            .find(|(_, order)| order.attempt.task_id.0 == task)
            .map(|(machine, _)| machine.clone());
        match placed {
            Some(machine) => {
                if matches!(action, Action::Reconcile(_)) {
                    self.start_bound(task, &machine)?;
                }
            }
            None => self.drain()?,
        }
        Ok(true)
    }

    pub(super) fn bound_trail(&self, task: &str) -> Result<Option<Vec<String>>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let trail = binding_trail(&journal, task).map_err(|_| FAILED)?;
        Ok((!trail.is_empty()).then(|| {
            trail
                .into_iter()
                .map(|step| format!("{step:?}").to_lowercase())
                .collect()
        }))
    }
}
