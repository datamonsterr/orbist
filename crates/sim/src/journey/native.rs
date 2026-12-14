use std::path::Path;

use orbist_engine::execution::{
    AgentError, Harness, Installed, Lease, LeaseError, ORBIST_ACTIONS, RoleBinding, Selection,
    Toolset, account_models, agent_launches, authorize_epoch, bar_device, begin_refresh, bind_role,
    discovered, driver_name, finish_agent, finish_refresh, held_agents, import_login, launch_agent,
    lease, list_account_models, logins, prompt_turn, record_discovery, role_binding, selection,
    set_instructions, set_selection, set_task_project, set_toolset, set_use_on, setting,
    steer_turn, store_lease, toolset, transcript, transfer_lease,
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
            Action::LoginFixture(..) => {}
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
                finish_agent(&mut journal, agent).map_err(|_| FAILED)?;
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
        if self.run_login(device, action)? {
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
                    Ok(_) | Err(AgentError::OverBudget { .. }) => {}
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
                    || fault == "delay refresh response" =>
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
