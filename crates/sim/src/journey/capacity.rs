use orbist_engine::execution::{
    self, Blocked, Context, Gauge, Harness, Model, Preset, Priority, Selection,
    TELEMETRY_FRESH_SECS, TELEMETRY_PROTOCOL, TelemetryReport, Urgency, Withdrawal, WorkKind,
    acknowledge_setting, backlog, capacity, context, demand, held_reason, pending_setting,
    refresh_models, report_shortfall, report_telemetry, reservations, routed, select_model,
    set_backlog, set_capacity, set_context, set_demand, set_selection, set_terms, terms,
    withdraw_account,
};

use orbist_domain::tasks::TaskId;
use orbist_engine::work::{self, Unprepared, prepare_copy};
use orbist_net::Transport;
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};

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

const BACKLOG: &str = "backlog";

impl Sim {
    pub(super) fn allocated(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Option<Result<Vec<String>, Unsupported>> {
        if let Some(found) = self.route_record(record) {
            return Some(Ok(found));
        }
        if let Some(found) = self.pool_record(record) {
            return Some(Ok(found));
        }
        let world = &self.world;
        Some(match record {
            Record::Owner(task) => self
                .controller(task)
                .map(|held| held.map_or_else(|| self.owners(task), |holder| vec![holder])),
            Record::Grants(subject) if world.batch.iter().any(|member| member == subject) => {
                work::grants(&self.coordinator, subject).map_err(|_| FAILED)
            }
            Record::Attempts => Ok(world
                .orders
                .iter()
                .map(|(_, order)| {
                    let attempt = &order.attempt;
                    format!("{}:{}", attempt.task_id.0, attempt.attempt_id.0)
                })
                .collect()),
            Record::Selection(task) => self.selected(device, task),
            Record::McpTools(_) | Record::ToolBudget(_) | Record::AcpRequests(_) => {
                self.agent_record(record)
            }
            Record::Held | Record::Launches if self.drives_natively().unwrap_or_default() => {
                self.agent_record(record)
            }
            Record::DriverCalls(agent) => self.acp_calls(agent),
            Record::Conversation(agent)
                if self.drives_natively().unwrap_or_default()
                    || self.native_driver().unwrap_or_default().is_some() =>
            {
                self.said(agent)
            }
            Record::Accounts | Record::LiveTokens(_) | Record::LeaseHolder(_) => {
                self.lease_record(device, record)
            }
            Record::LoginHolder(_) | Record::LoginEpoch(_) => self.lease_record(device, record),
            Record::ServiceStarts | Record::ResumedFrom | Record::ActiveAttempts => {
                self.service_record(record)
            }
            Record::SharedState(_) | Record::LastConfirmed => self.session_record(record),
            Record::LoginMode(agent)
            | Record::Session(agent)
            | Record::Draft(agent)
            | Record::AgentBinding(agent)
            | Record::Resumes(agent)
                if self.holds_session(agent) =>
            {
                self.session_record(record)
            }
            Record::ProviderMode(_) => self.provider_record(record),
            Record::Queue if self.drives_natively().unwrap_or_default() => {
                self.provider_record(record)
            }
            Record::DiscoveredDrivers => self.discovered_drivers(),
            Record::RoleBinding(role) => self.role_bound(role),
            Record::AvailableModels(account) => self.available_models(account),
            Record::Driver(agent) => self.driver_command_of(agent),
            Record::ExternalProcesses => self.external_processes(device),
            Record::Journal(task) => return self.bound_trail(task).transpose(),
            Record::Inputs(task) => Ok(world.typed.get(task).cloned().unwrap_or_default()),
            Record::Account(task) => self.chosen(task, "account"),
            Record::Model(task) => self.chosen(task, "model"),
            Record::Reused(task) => self.chosen(task, "session"),
            Record::Reserved(resource) => self.reserved(device, resource),
            Record::Peak(resource) => Ok(self.peak(device, resource)),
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
            Action::Account(account, machine) => self.sign_in(machine, account),
            Action::Pin(task, machine, account, model) => {
                self.pin(task, machine, account, model)?;
            }
            Action::Restrict(subject, change) if self.withdraws(subject, change) => {
                self.withdraw(subject, change)?;
            }
            Action::Launch("low") => {
                let mut journal = self.world.journal(&self.world.home)?;
                let mut known = demand(&journal, "low").map_err(|_| FAILED)?;
                known.urgency = Urgency::Low;
                set_demand(&mut journal, "low", &known).map_err(|_| FAILED)?;
                self.launch("low", None)?;
            }
            Action::Launch(task) if self.may_launch()? || self.needs_access(task) => {
                self.launch(task, None)?;
            }
            Action::Launch(_) | Action::Discover(_) | Action::Attach("desktop" | "headless") => {}
            Action::Place(task, machine) => self.launch(task, Some(machine))?,
            Action::Batch(tasks) => self.batch(tasks)?,
            Action::Pause(task) if self.world.batch.iter().any(|member| member == task) => {
                self.pause_batch_member(task)?;
            }
            Action::Slots(machine, value) => self.slots(machine, value)?,
            Action::Prepare(task) if device == self.home => self.prepare(task)?,
            Action::Prepare(task) if self.world.faults.contains_key(device) => {
                self.fail_preparation(device, task)?;
            }
            Action::Flood(name) => self.flood(name)?,
            Action::Apply(_) => {
                self.world.faults.remove(device);
                self.world.apply_settings(device)?;
                self.drain()?;
            }
            Action::Configure(subject, value) => return self.tune(subject, value),
            Action::Limit(subject, resource, value) => self.limit(subject, resource, value)?,
            Action::Demand(task, resource, value) => self.require_demand(task, resource, value)?,
            Action::Measure("quota", value) => {
                let mut journal = self.world.journal(&self.world.home)?;
                report_shortfall(&mut journal, device, value.ends_with("shortfall"))
                    .map_err(|_| FAILED)?;
            }
            Action::Measure(kind, value) => self.measure(device, kind, value)?,
            Action::Rebalance => self.rebalance_queued()?,
            Action::Replay(id) if self.delivered_grant(id)? => {}
            Action::Replay("capacity") => self.send_reading(device)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn tune(&mut self, subject: &str, value: &str) -> Result<bool, Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        if subject == "reserve" {
            let names: Vec<String> = self.nodes.keys().cloned().collect();
            for name in names {
                let mut known = capacity(&journal, &name).map_err(|_| FAILED)?;
                known.reserve = count(value)?;
                set_capacity(&mut journal, &name, &known).map_err(|_| FAILED)?;
            }
        } else if subject == BACKLOG {
            set_backlog(&mut journal, value == "enabled").map_err(|_| FAILED)?;
            self.drain()?;
        } else if value == "high priority" {
            let mut known = demand(&journal, subject).map_err(|_| FAILED)?;
            known.urgency = Urgency::High;
            set_demand(&mut journal, subject, &known).map_err(|_| FAILED)?;
        } else if subject == "judge" {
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
            self.world.configure(&self.home, subject, value)?;
            let due = pending_setting(&journal, subject).map_err(|_| FAILED)?;
            if let Some(due) = due {
                acknowledge_setting(&mut journal, &due).map_err(|_| FAILED)?;
            }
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
        let mut known = self.world.readings.get(device).cloned().unwrap_or_default();
        match kind {
            "battery" => {
                known.battery_percent =
                    Some(u8::try_from(number(value)?).map_err(|_| Unsupported("amount"))?);
            }
            "power" => known.on_battery = value == "battery",
            "capacity" => {}
            _ => {
                let gauge = gauge(kind).ok_or(Unsupported("measurement"))?;
                let used = match value {
                    "idle" => 0,
                    "busy" => 1,
                    other => number(other)?,
                };
                gauge.set(&mut known.used, used);
            }
        }
        self.world.readings.insert(device.to_owned(), known);
        if self.world.connected(device, &self.home) {
            self.send_reading(device)?;
        }
        Ok(())
    }

    fn send_reading(&mut self, device: &str) -> Result<(), Unsupported> {
        let fault = self.world.faults.get(device).cloned();
        let peer = self.claimed(device)?;
        let report = TelemetryReport {
            protocol: if fault.as_deref() == Some("incompatible") {
                TELEMETRY_PROTOCOL + 1
            } else {
                TELEMETRY_PROTOCOL
            },
            observed_at: self.now,
            telemetry: self.world.readings.get(device).cloned().unwrap_or_default(),
        };
        let received = if fault.as_deref() == Some("stale") {
            self.now + TELEMETRY_FRESH_SECS + 1
        } else {
            self.now
        };
        let mut journal = self.world.journal(&self.world.home)?;
        match report_telemetry(&mut journal, &self.coordinator, &peer, &report, received) {
            Ok(()) | Err(Blocked::Distrusted(_)) => Ok(()),
            Err(_) => Err(FAILED),
        }
    }

    pub(super) fn claimed(&mut self, device: &str) -> Result<PeerIdentity, Unsupported> {
        let mut peer = self
            .nodes
            .get(device)
            .map(|node| node.transport.local_identity().clone())
            .ok_or(Unsupported("unknown device"))?;
        match self.world.faults.get(device).map(String::as_str) {
            Some("revoked") => {
                self.coordinator
                    .revoke(&peer.node_key)
                    .map_err(|_| FAILED)?;
            }
            Some("wrong pin") => peer.node_key = NodeKey("node-impostor".to_owned()),
            Some("foreign tailnet") => peer.tailnet_id = TailnetId("other".to_owned()),
            _ => {}
        }
        Ok(peer)
    }

    pub(super) fn note_peaks(&mut self, machine: &str) -> Result<(), Unsupported> {
        for resource in [
            "agents", "builds", BACKLOG, "cpu", "ram", "disk", "network", "gpu",
        ] {
            let held = self
                .reserved(machine, resource)?
                .first()
                .and_then(|total| total.parse::<u64>().ok())
                .unwrap_or_default();
            let peak = self
                .world
                .peaks
                .entry((machine.to_owned(), resource.to_owned()))
                .or_default();
            *peak = held.max(*peak);
        }
        Ok(())
    }

    fn peak(&self, device: &str, resource: &str) -> Vec<String> {
        let key = (device.to_owned(), resource.to_owned());
        vec![
            self.world
                .peaks
                .get(&key)
                .copied()
                .unwrap_or_default()
                .to_string(),
        ]
    }

    pub(super) fn reserved(
        &self,
        device: &str,
        resource: &str,
    ) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let held = reservations(&journal).map_err(|_| FAILED)?;
        let held = held.iter().filter(|held| held.machine == device);
        let total: u64 = match resource {
            "agents" => held.filter(|held| held.kind == WorkKind::Agent).count() as u64,
            "builds" => held.filter(|held| held.kind == WorkKind::Build).count() as u64,
            BACKLOG => held.filter(|held| held.background).count() as u64,
            other => {
                let gauge = gauge(other).ok_or(Unsupported("resource"))?;
                held.map(|held| gauge.of(&held.resources)).sum()
            }
        };
        Ok(vec![total.to_string()])
    }

    fn pin(
        &mut self,
        task: &str,
        machine: &str,
        account: &str,
        model: &str,
    ) -> Result<(), Unsupported> {
        self.sign_in(machine, account);
        self.tune(&format!("model:{account}"), model)?;
        let mut journal = self.world.journal(&self.world.home)?;
        let chosen = Selection {
            machine: machine.to_owned(),
            account: account.to_owned(),
            model: model.to_owned(),
        };
        set_selection(&mut journal, task, &chosen).map_err(|_| FAILED)
    }

    fn withdraws(&self, subject: &str, change: &str) -> bool {
        match change {
            "disabled" | "removed" => self
                .world
                .signed_in
                .iter()
                .any(|(_, account)| account == subject),
            "revoked" | "capacity exhausted" => self.nodes.contains_key(subject),
            _ => false,
        }
    }

    fn withdraw(&mut self, subject: &str, change: &str) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        match change {
            "revoked" => {
                let key = self.node_key(subject)?;
                self.coordinator.revoke(&key).map(drop).map_err(|_| FAILED)
            }
            "capacity exhausted" => {
                let mut known = capacity(&journal, subject).map_err(|_| FAILED)?;
                known.agents = 0;
                set_capacity(&mut journal, subject, &known).map_err(|_| FAILED)
            }
            "removed" => {
                withdraw_account(&mut journal, subject, Withdrawal::Removed).map_err(|_| FAILED)
            }
            _ => withdraw_account(&mut journal, subject, Withdrawal::Disabled).map_err(|_| FAILED),
        }
    }

    fn fail_preparation(&mut self, device: &str, task: &str) -> Result<(), Unsupported> {
        let reason = match self.world.faults.get(device).map(String::as_str) {
            Some("full disk") => Unprepared::DiskFull,
            Some("incompatible worker") => Unprepared::Incompatible,
            Some("offline") => Unprepared::Offline,
            _ => return Err(Unsupported("preparation fault")),
        };
        prepare_copy(&mut self.coordinator, &TaskId(task.to_owned()), Err(reason))
            .map(drop)
            .map_err(|_| FAILED)
    }

    pub(super) fn held(&self, task: &str) -> Result<bool, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(held_reason(&journal, task).map_err(|_| FAILED)?.is_some())
    }

    pub(super) fn slots(&mut self, machine: &str, value: &str) -> Result<(), Unsupported> {
        self.limit(machine, "agents", value)
    }

    pub(super) fn prepare(&mut self, task: &str) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        if backlog(&journal).map_err(|_| FAILED)? {
            let mut known = demand(&journal, task).map_err(|_| FAILED)?;
            known.priority = Priority::Background { opted_in: true };
            set_demand(&mut journal, task, &known).map_err(|_| FAILED)?;
        }
        Ok(())
    }

    pub(super) fn flood(&mut self, name: &str) -> Result<(), Unsupported> {
        if name != BACKLOG {
            return self.launch(name, None);
        }
        let mut journal = self.world.journal(&self.world.home)?;
        for turn in 1..=3 {
            let task = format!("{name}{turn}");
            let mut known = demand(&journal, &task).map_err(|_| FAILED)?;
            known.priority = Priority::Background { opted_in: false };
            set_demand(&mut journal, &task, &known).map_err(|_| FAILED)?;
            self.world.waiting.push((task, None));
        }
        self.drain()
    }

    pub(super) fn batch(&mut self, tasks: &str) -> Result<(), Unsupported> {
        for task in tasks.split(',') {
            let mut journal = self.world.journal(&self.world.home)?;
            let template = task.trim_end_matches(|last: char| last.is_ascii_digit());
            let mut known = demand(&journal, template).map_err(|_| FAILED)?;
            if template == "build" {
                known.kind = WorkKind::Build;
                known.priority = Priority::Interactive;
            }
            set_demand(&mut journal, task, &known).map_err(|_| FAILED)?;
            self.world.batch.push(task.to_owned());
            self.launch(task, None)?;
        }
        Ok(())
    }

    fn delivered_grant(&self, id: &str) -> Result<bool, Unsupported> {
        if !self.world.bound.contains_key(id) {
            return Ok(false);
        }
        let journal = self.world.journal(&self.world.home)?;
        let recorded = execution::effect(&journal, id).map_err(|_| FAILED)?;
        Ok(recorded.is_some_and(|record| record.result.is_some()))
    }

    fn pause_batch_member(&mut self, paused: &str) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        execution::queue(&mut journal, paused).map_err(|_| FAILED)?;
        execution::release(&mut journal, paused).map_err(|_| FAILED)?;
        let siblings: Vec<TaskId> = self
            .world
            .batch
            .iter()
            .filter(|member| *member != paused)
            .map(|member| TaskId(member.clone()))
            .collect();
        for sibling in
            work::finish_verified(&mut self.coordinator, &siblings).map_err(|_| FAILED)?
        {
            self.release(&sibling.0)?;
        }
        Ok(())
    }

    pub(super) fn release(&mut self, task: &str) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        execution::release(&mut journal, task).map_err(|_| FAILED)
    }

    fn selected(&self, device: &str, task: &str) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let found = routed(&journal, task).map_err(|_| FAILED)?;
        Ok(found
            .filter(|found| found.machine == device)
            .map_or_else(Vec::new, |found| {
                [
                    Some(found.machine),
                    found.account,
                    found.model.map(|model| model.name),
                ]
                .into_iter()
                .flatten()
                .collect()
            }))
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
