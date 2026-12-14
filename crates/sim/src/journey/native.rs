use std::path::Path;

use orbist_engine::execution::{
    Harness, Installed, agent_launches, discovered, driver_name, launch_agent, record_discovery,
    record_login, setting,
};

use super::{Action, Unsupported};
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
                launch_agent(&mut journal, Path::new(""), agent, account).map_err(|_| FAILED)?;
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
