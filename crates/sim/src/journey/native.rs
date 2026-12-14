use std::path::Path;

use orbist_engine::execution::{
    AgentError, Harness, Installed, ORBIST_ACTIONS, RoleBinding, Selection, Toolset,
    account_models, agent_launches, bind_role, discovered, driver_name, held_agents, launch_agent,
    list_account_models, logins, record_discovery, record_login, role_binding, selection,
    set_instructions, set_selection, set_task_project, set_toolset, set_use_on, setting, toolset,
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

    pub(super) fn run_native(&mut self, action: Action<'_>) -> Result<bool, Unsupported> {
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
            Action::ImportLogin(provider, account, _) => {
                let mut journal = self.world.journal(&self.world.home)?;
                record_login(&mut journal, account, provider).map_err(|_| FAILED)?;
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
                .map_or_else(Vec::new, |append| {
                    vec![format!("_meta.antigravity.systemPrompt.append={append}")]
                }),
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
