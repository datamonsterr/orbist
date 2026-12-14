use std::path::Path;

use orbist_engine::execution::{
    AgentError, AgentSession, Harness, Installed, Lease, LeaseError, ORBIST_ACTIONS, RoleBinding,
    Selection, SwitchError, Toolset, account_models, agent_launches, agent_session,
    authorize_epoch, bar_device, begin_refresh, bind_role, discovered, driver_name, finish_agent,
    finish_refresh, harness_for, held_agents, import_login, keep_session, launch_agent, lease,
    list_account_models, login, logins, prompt_turn, provider_mode, queued_agents,
    record_discovery, record_login, role_binding, selection, set_instructions, set_provider_mode,
    set_selection, set_task_project, set_toolset, set_use_on, setting, shared_state, steer_turn,
    store_lease, switch_login, toolset, transcript, transfer_lease,
};

use super::{Action, Record, Unsupported};
use crate::{Sim, world::FAILED};

fn harness_of(driver: &str) -> Result<Harness, Unsupported> {
    Harness::ALL
        .into_iter()
        .find(|harness| driver_name(*harness).as_deref() == Some(driver))
        .ok_or(Unsupported("driver"))
}

impl Sim {
    pub(super) fn native_driver(&self) -> Result<Option<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(setting(&journal, "driver").map_err(|_| FAILED)?.value)
    }

    pub(super) fn provider_record(&self, record: Record<'_>) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(match record {
            Record::ProviderMode(provider) => {
                vec![provider_mode(&journal, provider).map_err(|_| FAILED)?]
            }
            Record::Queue => queued_agents(&journal)
                .map_err(|_| FAILED)?
                .into_iter()
                .map(|waiting| waiting.agent)
                .collect(),
            _ => return Err(Unsupported("record")),
        })
    }

    fn session_of(&self, agent: &str) -> Result<Option<AgentSession>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        agent_session(&journal, agent).map_err(|_| FAILED)
    }

    fn open_session(&mut self, agent: &str) -> Result<Option<AgentSession>, Unsupported> {
        if let Some(held) = self.session_of(agent)? {
            return Ok(Some(held));
        }
        let mut journal = self.world.journal(&self.world.home)?;
        let Some(chosen) = selection(&journal, agent).map_err(|_| FAILED)? else {
            return Ok(None);
        };
        let held = AgentSession {
            account: chosen.account.clone(),
            mode: format!("Pinned:{}", chosen.account),
            session: format!("session-{agent}"),
            ..AgentSession::default()
        };
        keep_session(&mut journal, agent, &held).map_err(|_| FAILED)?;
        Ok(Some(held))
    }

    fn switch(&mut self, agent: &str, mode: &str) -> Result<(), Unsupported> {
        let Some(before) = self.open_session(agent)? else {
            return Err(Unsupported("no session"));
        };
        self.register_signed_in()?;
        let mut journal = self.world.journal(&self.world.home)?;
        let next = match switch_login(&mut journal, agent, mode) {
            Ok(next) => next,
            Err(SwitchError::Journal(_)) => return Err(FAILED),
            Err(refusal) => {
                let home = self.home.clone();
                self.world
                    .refusals
                    .entry(home)
                    .or_default()
                    .push(refusal.to_string());
                return Ok(());
            }
        };
        self.share(&before.account, &next.account)?;
        let journal = self.world.journal(&self.world.home)?;
        if let Some(chosen) = selection(&journal, agent).map_err(|_| FAILED)? {
            let model = chosen.model.clone();
            self.tune(&format!("model:{}", next.account), &model)?;
            let mut journal = self.world.journal(&self.world.home)?;
            let chosen = Selection {
                account: next.account,
                ..chosen
            };
            set_selection(&mut journal, agent, &chosen).map_err(|_| FAILED)?;
        }
        Ok(())
    }

    fn register_signed_in(&mut self) -> Result<(), Unsupported> {
        if self.native_driver()?.as_deref() != Some("codex app-server") {
            return Ok(());
        }
        let mut journal = self.world.journal(&self.world.home)?;
        for (_, account) in &self.world.signed_in {
            if login(&journal, account).map_err(|_| FAILED)?.is_none() {
                record_login(&mut journal, account, "codex").map_err(|_| FAILED)?;
            }
        }
        Ok(())
    }

    fn share(&mut self, from: &str, to: &str) -> Result<(), Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let provider = |account: &str| {
            login(&journal, account)
                .ok()
                .flatten()
                .map(|login| harness_for(&login.provider))
        };
        let (Some(source), Some(target)) = (provider(from), provider(to)) else {
            return Ok(());
        };
        if from == to || source != target {
            return Ok(());
        }
        let shared = shared_state(source)
            .iter()
            .map(|&(label, _)| label)
            .filter(|label| {
                self.world
                    .fixtures
                    .contains(&(from.to_owned(), (*label).to_owned()))
            })
            .map(str::to_owned)
            .collect();
        self.world.shared.insert(to.to_owned(), shared);
        Ok(())
    }

    fn checkpoint_agent(&mut self, agent: &str) -> Result<(), Unsupported> {
        let Some(held) = self.session_of(agent)? else {
            return Err(Unsupported("no session"));
        };
        let checkpoint = format!("checkpoint-{agent}");
        let delayed = self
            .world
            .faults
            .contains_key("delay checkpoint confirmation");
        let held = AgentSession {
            confirmed: (!delayed).then(|| checkpoint.clone()),
            checkpoint: Some(checkpoint),
            ..held
        };
        let mut journal = self.world.journal(&self.world.home)?;
        keep_session(&mut journal, agent, &held).map_err(|_| FAILED)
    }

    fn confirm_checkpoints(&mut self) -> Result<(), Unsupported> {
        self.world.faults.remove("delay checkpoint confirmation");
        let mut journal = self.world.journal(&self.world.home)?;
        for launch in agent_launches(&journal).map_err(|_| FAILED)? {
            let held = agent_session(&journal, &launch.agent).map_err(|_| FAILED)?;
            if let Some(held) = held {
                let held = AgentSession {
                    confirmed: held.checkpoint.clone(),
                    ..held
                };
                keep_session(&mut journal, &launch.agent, &held).map_err(|_| FAILED)?;
            }
        }
        Ok(())
    }

    fn run_session(&mut self, action: Action<'_>) -> Result<bool, Unsupported> {
        match action {
            Action::CodexHome(..) => {}
            Action::SwitchLogin(agent, _, mode) => self.switch(agent, mode)?,
            Action::Draft(agent, draft) if self.open_session(agent)?.is_some() => {
                let held = self.open_session(agent)?.ok_or(FAILED)?;
                let held = AgentSession {
                    draft: draft.to_owned(),
                    ..held
                };
                let mut journal = self.world.journal(&self.world.home)?;
                keep_session(&mut journal, agent, &held).map_err(|_| FAILED)?;
            }
            Action::Checkpoint(agent) if self.launched(agent)? => self.checkpoint_agent(agent)?,
            Action::Deliver("checkpoint confirmation") => self.confirm_checkpoints()?,
            Action::Turn(agent, text) if self.session_of(agent)?.is_some() => {
                let mut journal = self.world.journal(&self.world.home)?;
                prompt_turn(&mut journal, agent, text).map_err(|_| FAILED)?;
                if selection(&journal, agent).map_err(|_| FAILED)?.is_some() {
                    self.release(agent)?;
                    self.launch(agent, None)?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn session_record(&self, record: Record<'_>) -> Result<Vec<String>, Unsupported> {
        Ok(match record {
            Record::SharedState(account) => {
                self.world.shared.get(account).cloned().unwrap_or_default()
            }
            Record::LoginMode(agent) => self.field(agent, |held| vec![held.mode])?,
            Record::Session(agent) => self.field(agent, |held| vec![held.session])?,
            Record::Draft(agent) => self.field(agent, |held| vec![held.draft])?,
            Record::AgentBinding(agent) => self.field(agent, |held| vec![held.account])?,
            Record::Resumes(agent) => self.field(agent, |held| held.resumes)?,
            Record::LastConfirmed => {
                let journal = self.world.journal(&self.world.home)?;
                let mut confirmed = Vec::new();
                for launch in agent_launches(&journal).map_err(|_| FAILED)? {
                    let held = agent_session(&journal, &launch.agent).map_err(|_| FAILED)?;
                    confirmed.extend(held.and_then(|held| held.confirmed));
                }
                confirmed
            }
            _ => return Err(Unsupported("record")),
        })
    }

    fn field(
        &self,
        agent: &str,
        read: impl FnOnce(AgentSession) -> Vec<String>,
    ) -> Result<Vec<String>, Unsupported> {
        Ok(self.session_of(agent)?.map_or_else(Vec::new, read))
    }

    pub(super) fn holds_session(&self, agent: &str) -> bool {
        self.session_of(agent).is_ok_and(|held| held.is_some())
    }

    fn run_login(&mut self, device: &str, action: Action<'_>) -> Result<bool, Unsupported> {
        match action {
            Action::ImportLogin(provider, account, origin) => {
                let mut journal = self.world.journal(&self.world.home)?;
                import_login(&mut journal, account, provider, device, origin)
                    .map_err(|_| FAILED)?;
                self.sign_in(device, account);
            }
            Action::TransferLease(account, target, epoch) => {
                self.transfer(account, target, epoch)?;
            }
            Action::RefreshLogin(account, epoch) => {
                let mut journal = self.world.journal(&self.world.home)?;
                let outcome = begin_refresh(&mut journal, account, device, epoch);
                if outcome.is_ok() && !self.world.faults.contains_key("delay refresh response") {
                    finish_refresh(&mut journal, account).map_err(|_| FAILED)?;
                }
                self.refused(device, outcome)?;
            }
            Action::ProviderMode(provider, mode) => {
                let mut journal = self.world.journal(&self.world.home)?;
                set_provider_mode(&mut journal, provider, mode).map_err(|_| FAILED)?;
            }
            Action::LoginFixture(account, file, _) => {
                self.world
                    .fixtures
                    .insert((account.to_owned(), file.to_owned()));
            }
            Action::LoginLease(account, holder, epoch) => {
                let mut journal = self.world.journal(&self.world.home)?;
                let imported = import_login(&mut journal, account, "codex", holder, "local")
                    .map_err(|_| FAILED)?;
                store_lease(&mut journal, &Lease { epoch, ..imported }).map_err(|_| FAILED)?;
            }
            Action::Revoke(machine) if self.drives_natively()? => {
                let mut journal = self.world.journal(&self.world.home)?;
                bar_device(&mut journal, machine).map_err(|_| FAILED)?;
                return Ok(false);
            }
            Action::RaceLease(account, first, second)
            | Action::RaceLeaseTransfers(account, first, second) => {
                let epoch = self.holder(account)?.ok_or(FAILED)?.epoch;
                self.transfer(account, first, epoch)?;
                self.transfer(account, second, epoch)?;
            }
            Action::UseLoginEpoch(account, epoch) => {
                let journal = self.world.journal(&self.world.home)?;
                let outcome = authorize_epoch(&journal, account, device, epoch);
                self.refused(device, outcome)?;
            }
            Action::Deliver("refresh response") => {
                let mut journal = self.world.journal(&self.world.home)?;
                let waiting: Vec<String> = logins(&journal)
                    .map_err(|_| FAILED)?
                    .into_iter()
                    .map(|login| login.account)
                    .collect();
                for account in waiting {
                    finish_refresh(&mut journal, &account).map_err(|_| FAILED)?;
                }
            }
            Action::Finish(agent) if self.launched(agent)? => {
                let mut journal = self.world.journal(&self.world.home)?;
                finish_agent(&mut journal, Path::new(""), agent).map_err(|_| FAILED)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn run_native(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        if self.run_session(action)? || self.run_login(device, action)? {
            return Ok(true);
        }
        match action {
            Action::NativeRuntime(driver) => {
                let home = self.home.clone();
                self.world.configure(&home, "driver", driver)?;
            }
            Action::Discover(machine) => {
                let Some(driver) = self.native_driver()? else {
                    return Ok(false);
                };
                let found = [Installed {
                    harness: harness_of(&driver)?,
                    version: "recorded".to_owned(),
                }];
                let peer = self.claimed(machine)?;
                let mut journal = self.world.journal(&self.world.home)?;
                record_discovery(&mut journal, &self.coordinator, &peer, machine, &found)
                    .map_err(|_| FAILED)?;
            }
            Action::LaunchAgent(agent, account) => {
                let mut journal = self.world.journal(&self.world.home)?;
                match launch_agent(&mut journal, Path::new(""), agent, account) {
                    Ok(_) | Err(AgentError::Queued | AgentError::OverBudget { .. }) => {}
                    Err(_) => return Err(FAILED),
                }
            }
            Action::BindRole(role, driver, account, model) => {
                self.bind(role, driver, account, model)?;
            }
            Action::Turn(role, _) if self.bound_role(role)?.is_some() => {
                self.release(role)?;
                self.launch(role, None)?;
            }
            Action::UseOn(account, project) => {
                let mut journal = self.world.journal(&self.world.home)?;
                set_use_on(&mut journal, account, &[project]).map_err(|_| FAILED)?;
            }
            Action::ProjectTask(task, project) => {
                let mut journal = self.world.journal(&self.world.home)?;
                set_task_project(&mut journal, task, project).map_err(|_| FAILED)?;
            }
            Action::ModelList(account, model) => {
                let mut journal = self.world.journal(&self.world.home)?;
                list_account_models(&mut journal, account, &[model]).map_err(|_| FAILED)?;
            }
            Action::SwitchModel(task, model) if self.owners(task).is_empty() => {
                let journal = self.world.journal(&self.world.home)?;
                let Some(chosen) = selection(&journal, task).map_err(|_| FAILED)? else {
                    return Ok(false);
                };
                self.tune(&format!("model:{}", chosen.account), model)?;
                let mut journal = self.world.journal(&self.world.home)?;
                let chosen = Selection {
                    model: model.to_owned(),
                    ..chosen
                };
                set_selection(&mut journal, task, &chosen).map_err(|_| FAILED)?;
            }
            Action::Instruct(agent, instructions) if self.drives_natively()? => {
                let mut journal = self.world.journal(&self.world.home)?;
                set_instructions(&mut journal, agent, instructions).map_err(|_| FAILED)?;
            }
            Action::McpBudget(agent, tools, limit) => {
                let tools = ORBIST_ACTIONS
                    .iter()
                    .take(tools)
                    .map(|&tool| tool.to_owned())
                    .collect();
                let mut journal = self.world.journal(&self.world.home)?;
                set_toolset(&mut journal, agent, &Toolset { tools, limit }).map_err(|_| FAILED)?;
            }
            Action::Turn(agent, text) if self.speaks_acp(agent)? => {
                let mut journal = self.world.journal(&self.world.home)?;
                prompt_turn(&mut journal, agent, text).map_err(|_| FAILED)?;
            }
            Action::Steer(agent, text) if self.speaks_acp(agent)? => {
                let concurrent = !self
                    .world
                    .faults
                    .values()
                    .any(|fault| fault.contains("concurrent"));
                let mut journal = self.world.journal(&self.world.home)?;
                steer_turn(&mut journal, agent, text, text, concurrent).map_err(|_| FAILED)?;
            }
            Action::Replay(agent) if self.speaks_acp(agent)? => {}
            Action::Fault(fault)
                if fault.contains("concurrent")
                    || fault == "lose steering acknowledgement"
                    || fault == "delay refresh response"
                    || fault == "delay checkpoint confirmation" =>
            {
                self.world.faults.insert(fault.to_owned(), fault.to_owned());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn discovered_drivers(&self) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let mut listed = Vec::new();
        for machine in self.nodes.keys() {
            for installed in discovered(&journal, machine).map_err(|_| FAILED)? {
                let Some(name) = driver_name(installed.harness) else {
                    continue;
                };
                for (device, account) in &self.world.signed_in {
                    if device == machine {
                        listed.push(format!("{machine}:{name}:{account}"));
                    }
                }
            }
        }
        listed.sort();
        Ok(listed)
    }

    fn launched(&self, agent: &str) -> Result<bool, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(agent_launches(&journal)
            .map_err(|_| FAILED)?
            .iter()
            .any(|launch| launch.agent == agent))
    }

    fn refused<T>(
        &mut self,
        device: &str,
        outcome: Result<T, LeaseError>,
    ) -> Result<Option<T>, Unsupported> {
        match outcome {
            Ok(value) => Ok(Some(value)),
            Err(LeaseError::Journal(_) | LeaseError::Login(_) | LeaseError::Unknown) => Err(FAILED),
            Err(refusal) => {
                self.world
                    .refusals
                    .entry(device.to_owned())
                    .or_default()
                    .push(refusal.to_string());
                Ok(None)
            }
        }
    }

    fn transfer(&mut self, account: &str, target: &str, epoch: u64) -> Result<(), Unsupported> {
        let mut journal = self.world.journal(&self.world.home)?;
        let outcome = transfer_lease(&mut journal, account, target, epoch);
        let home = self.home.clone();
        if let Some(moved) = self.refused(&home, outcome)? {
            self.world.signed_in.retain(|(_, known)| known != account);
            self.sign_in(&moved.holder, account);
        }
        Ok(())
    }

    fn holder(&self, account: &str) -> Result<Option<Lease>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        lease(&journal, account).map_err(|_| FAILED)
    }

    pub(super) fn lease_record(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Result<Vec<String>, Unsupported> {
        Ok(match record {
            Record::Accounts => {
                let journal = self.world.journal(&self.world.home)?;
                logins(&journal)
                    .map_err(|_| FAILED)?
                    .into_iter()
                    .map(|login| login.account)
                    .collect()
            }
            Record::LiveTokens(account) => self
                .holder(account)?
                .filter(|lease| lease.holder == device)
                .map_or_else(Vec::new, |_| vec![format!("token:{account}")]),
            Record::LeaseHolder(account) => self.holder(account)?.map_or_else(Vec::new, |lease| {
                vec![format!("{}:{}", lease.holder, lease.epoch)]
            }),
            Record::LoginHolder(account) => self
                .holder(account)?
                .map_or_else(Vec::new, |lease| vec![lease.holder]),
            Record::LoginEpoch(account) => self
                .holder(account)?
                .map_or_else(Vec::new, |lease| vec![lease.epoch.to_string()]),
            _ => return Err(Unsupported("record")),
        })
    }

    fn speaks_acp(&self, agent: &str) -> Result<bool, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let launched = agent_launches(&journal)
            .map_err(|_| FAILED)?
            .iter()
            .any(|launch| {
                launch.agent == agent
                    && launch.command.first().is_some_and(|name| name == "agy acp")
            });
        let pinned = self.native_driver()?.as_deref() == Some("agy acp")
            && selection(&journal, agent).map_err(|_| FAILED)?.is_some();
        Ok(launched || pinned)
    }

    pub(super) fn said(&self, agent: &str) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(transcript(&journal, agent)
            .map_err(|_| FAILED)?
            .conversation)
    }

    pub(super) fn acp_calls(&self, agent: &str) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(transcript(&journal, agent).map_err(|_| FAILED)?.calls)
    }

    pub(super) fn drives_natively(&self) -> Result<bool, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(!logins(&journal).map_err(|_| FAILED)?.is_empty())
    }

    pub(super) fn agent_record(&self, record: Record<'_>) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let launches = agent_launches(&journal).map_err(|_| FAILED)?;
        let find = |agent: &str| launches.iter().find(|launch| launch.agent == agent);
        Ok(match record {
            Record::Held => held_agents(&journal).map_err(|_| FAILED)?,
            Record::Launches => launches.iter().map(|launch| launch.agent.clone()).collect(),
            Record::McpTools(agent) => {
                find(agent).map_or_else(Vec::new, |launch| launch.tools.clone())
            }
            Record::ToolBudget(agent) => {
                let set = toolset(&journal, agent).map_err(|_| FAILED)?;
                let mut budget = vec![format!("{}/{}", set.tools.len(), set.limit)];
                if set.excess() > 0 {
                    budget.push(format!("excess:{}", set.excess()));
                }
                budget
            }
            Record::AcpRequests(agent) => find(agent)
                .and_then(|launch| launch.instructions.as_ref())
                .map(|append| format!("_meta.antigravity.systemPrompt.append={append}"))
                .into_iter()
                .chain(self.acp_calls(agent)?)
                .collect(),
            _ => return Err(Unsupported("record")),
        })
    }

    fn bound_role(&self, role: &str) -> Result<Option<RoleBinding>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        role_binding(&journal, role).map_err(|_| FAILED)
    }

    fn bind(
        &mut self,
        role: &str,
        driver: &str,
        account: &str,
        model: &str,
    ) -> Result<(), Unsupported> {
        let machine = self
            .world
            .signed_in
            .iter()
            .find(|(_, known)| known == account)
            .map(|(machine, _)| machine.clone())
            .ok_or(Unsupported("signed-out account"))?;
        self.tune(&format!("model:{account}"), model)?;
        let mut journal = self.world.journal(&self.world.home)?;
        let binding = RoleBinding {
            driver: driver.to_owned(),
            account: account.to_owned(),
            model: model.to_owned(),
        };
        bind_role(&mut journal, role, &binding).map_err(|_| FAILED)?;
        let chosen = Selection {
            machine,
            account: account.to_owned(),
            model: model.to_owned(),
        };
        set_selection(&mut journal, role, &chosen).map_err(|_| FAILED)
    }

    pub(super) fn role_bound(&self, role: &str) -> Result<Vec<String>, Unsupported> {
        Ok(self.bound_role(role)?.map_or_else(Vec::new, |bound| {
            vec![bound.driver, bound.account, bound.model]
        }))
    }

    pub(super) fn available_models(&self, account: &str) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(account_models(&journal, account)
            .map_err(|_| FAILED)?
            .unwrap_or_default())
    }

    pub(super) fn driver_command_of(&self, agent: &str) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        Ok(agent_launches(&journal)
            .map_err(|_| FAILED)?
            .into_iter()
            .find(|launched| launched.agent == agent)
            .map_or_else(Vec::new, |launched| launched.command))
    }

    pub(super) fn running(&self, device: &str) -> Result<Vec<String>, Unsupported> {
        let journal = self.world.journal(&self.world.home)?;
        let launched = agent_launches(&journal).map_err(|_| FAILED)?;
        if launched.is_empty() {
            if self.role(device) == Some(orbist_protocol::Role::Phone) {
                return Ok(self.world.assigned.keys().cloned().collect());
            }
            if self.world.orders.is_empty() {
                let sees_all = device == self.home
                    || self.role(device) == Some(orbist_protocol::Role::Standby);
                return Ok(self
                    .world
                    .assigned
                    .iter()
                    .filter(|(_, worker)| sees_all || worker.as_str() == device)
                    .map(|(task, _)| task.clone())
                    .collect());
            }
            return Ok(self.running_on(device));
        }
        Ok(launched.into_iter().map(|launch| launch.agent).collect())
    }

    pub(super) fn external_processes(&self, device: &str) -> Result<Vec<String>, Unsupported> {
        let Some(driver) = self.native_driver()? else {
            return Ok(Vec::new());
        };
        Ok(self
            .world
            .adapter_launches
            .iter()
            .filter(|launched| launched.machine == device)
            .map(|_| driver.clone())
            .collect())
    }
}
