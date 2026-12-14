use orbist_engine::execution::{
    self, Context, Gauge, Harness, Model, Preset, Priority, WorkKind, capacity, context, demand,
    refresh_models, routed, select_model, set_capacity, set_context, set_demand, set_telemetry,
    set_terms, telemetry, terms,
};

use super::{Action, Record, Unsupported};
use crate::{Sim, world::FAILED};

fn gauge(name: &str) -> Option<Gauge> {
    match name {
        "cpu" => Some(Gauge::Cpu),
        "ram" => Some(Gauge::Ram),
        "disk" => Some(Gauge::Disk),
        "network" => Some(Gauge::Network),
        "gpu" => Some(Gauge::Gpu),
        _ => None,
    }
}

fn preset(name: &str) -> Option<Preset> {
    match name {
        "Dedicated" => Some(Preset::Dedicated),
        "Balanced" => Some(Preset::Balanced),
        "Background" => Some(Preset::Background),
        "Paused" => Some(Preset::Paused),
        _ => None,
    }
}

fn number(text: &str) -> Result<u64, Unsupported> {
    text.parse().map_err(|_| Unsupported("amount"))
}

fn count(text: &str) -> Result<u32, Unsupported> {
    text.parse().map_err(|_| Unsupported("count"))
}

impl Sim {
    pub(super) fn allocated(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        let world = &self.world;
        Some(match record {
            Record::Owner(task) => self
                .controller(task)
                .map(|held| held.map_or_else(|| self.owners(task), |holder| vec![holder])),
            Record::Inputs(task) => Ok(world.typed.get(task).cloned().unwrap_or_default()),
            Record::Account(task) => self.chosen(task, "account"),
            Record::Model(task) => self.chosen(task, "model"),
            Record::Reused(task) => self.chosen(task, "session"),
            Record::Judgments => Ok(vec![world.small.asked.to_string()]),
            Record::Pending => world.pending_settings(),
            Record::File(task) if world.openers.contains(device) => Ok(world
                .viewed
                .get(&(device.to_owned(), task.to_owned()))
                .cloned()
                .into_iter()
                .collect()),
            Record::File(name) if world.folders.contains_key(device) => Ok(world
                .folders
                .get(device)
                .and_then(|folder| std::fs::read_to_string(folder.path().join(name)).ok())
                .into_iter()
                .collect()),
            _ => return None,
        })
    }

    pub(super) fn allocate(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        match action {
            Action::Launch(task) if self.may_launch()? || self.needs_access(task) => {
                self.launch(task, None)?;
            }
            Action::Launch(_) => {}
            Action::Place(task, machine) => self.launch(task, Some(machine))?,
            Action::Batch(tasks) => self.batch(tasks)?,
            Action::Apply(_) => {
                self.world.faults.remove(device);
                self.world.apply_settings(device)?;
                self.drain()?;
            }
            Action::Configure(subject, value) => return self.tune(subject, value),
            Action::Limit(subject, resource, value) => self.limit(subject, resource, value)?,
            Action::Demand(task, resource, value) => self.require_demand(task, resource, value)?,
            Action::Measure(kind, value) => self.measure(device, kind, value)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn tune(&mut self, subject: &str, value: &str) -> Result<bool, Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        if subject == "judge" {
            self.world.small.preference = Some(value.to_owned());
        } else if let Some(account) = subject.strip_prefix("model:") {
            let model = Model {
                name: value.to_owned(),
                reasoning: None,
                speed: None,
            };
            refresh_models(&mut journal, Harness::Claude, std::slice::from_ref(&model))
                .map_err(|_| FAILED)?;
            select_model(&mut journal, account, Harness::Claude, &model).map_err(|_| FAILED)?;
        } else if let (true, Some(preset)) = (self.nodes.contains_key(subject), preset(value)) {
            let mut known = capacity(&journal, subject).map_err(|_| FAILED)?;
            known.preset = preset;
            set_capacity(&mut journal, subject, &known).map_err(|_| FAILED)?;
            return Ok(false);
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    pub(super) fn limit(
        &mut self,
        subject: &str,
        resource: &str,
        value: &str,
    ) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        if self.nodes.contains_key(subject) {
            let mut known = capacity(&journal, subject).map_err(|_| FAILED)?;
            match resource {
                "agents" => known.agents = count(value)?,
                "builds" => known.builds = count(value)?,
                other => {
                    let gauge = gauge(other).ok_or(Unsupported("resource"))?;
                    known.caps.insert(gauge, number(value)?);
                }
            }
            return set_capacity(&mut journal, subject, &known).map_err(|_| FAILED);
        }
        let mut known = terms(&journal, subject).map_err(|_| FAILED)?;
        match resource {
            "budget" => known.budget = Some(number(value)?),
            "reset" => known.resets_in = Some(number(value)?),
            _ => return Err(Unsupported("resource")),
        }
        set_terms(&mut journal, subject, known).map_err(|_| FAILED)
    }

    pub(super) fn require_demand(
        &mut self,
        task: &str,
        resource: &str,
        value: &str,
    ) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        let mut known = demand(&journal, task).map_err(|_| FAILED)?;
        if resource == "tokens" {
            known.tokens = number(value)?;
        } else {
            let gauge = gauge(resource).ok_or(Unsupported("resource"))?;
            gauge.set(&mut known.resources, number(value)?);
        }
        set_demand(&mut journal, task, &known).map_err(|_| FAILED)
    }

    pub(super) fn measure(
        &mut self,
        device: &str,
        kind: &str,
        value: &str,
    ) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        if matches!(kind, "session" | "files") {
            let mut known: Context = context(&journal, value, device).map_err(|_| FAILED)?;
            if kind == "session" {
                known.authorized = true;
            } else {
                known.local_files = true;
            }
            return set_context(&mut journal, value, device, known).map_err(|_| FAILED);
        }
        let mut known = telemetry(&journal, device).map_err(|_| FAILED)?;
        if kind == "battery" {
            known.battery_percent =
                Some(u8::try_from(number(value)?).map_err(|_| Unsupported("amount"))?);
        } else {
            let gauge = gauge(kind).ok_or(Unsupported("measurement"))?;
            let used = if value == "idle" { 0 } else { number(value)? };
            gauge.set(&mut known.used, used);
        }
        set_telemetry(&mut journal, device, &known).map_err(|_| FAILED)
    }

    pub(super) fn batch(&mut self, tasks: &str) -> Result<(), Unsupported> {
        for task in tasks.split(',') {
            if task.starts_with("build") {
                let mut journal = self.world.journal(&self.world.home)?;
                let mut known = demand(&journal, task).map_err(|_| FAILED)?;
                known.kind = WorkKind::Build;
                known.priority = Priority::Interactive;
                set_demand(&mut journal, task, &known).map_err(|_| FAILED)?;
            }
            self.launch(task, None)?;
        }
        Ok(())
    }

    pub(super) fn release(&mut self, task: &str) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        execution::release(&mut journal, task).map_err(|_| FAILED)
    }

    pub(super) fn chosen(&self, task: &str, part: &str) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let Some(found) = routed(&journal, task).map_err(|_| FAILED)? else {
            return Ok(Vec::new());
        };
        Ok(match part {
            "account" => found.account.into_iter().collect(),
            "model" => found.model.map(|model| model.name).into_iter().collect(),
            _ => vec![found.reuse_session.to_string()],
        })
    }
}
