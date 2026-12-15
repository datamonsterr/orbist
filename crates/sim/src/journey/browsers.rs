use std::collections::{BTreeMap, BTreeSet};

use orbist_domain::tasks::TaskId;
use orbist_engine::{
    execution::{Request, permit, policy_revision},
    work::{self, Browser, BrowserError, Page},
};
use orbist_net::Transport;
use orbist_policy::{Operation, Permission};
use secrecy::{ExposeSecret, SecretString};

use super::{Action, Unsupported};
use crate::{
    Sim,
    world::{FAILED, SECRET},
};

const SIGN_IN: &str = "browser.sign-in";

#[derive(Default)]
struct SimBrowser;

impl Browser for SimBrowser {
    fn load(&mut self, _task: &TaskId, site: &str) -> Page {
        Page {
            frame: format!("loaded {site}"),
            needs_sign_in: site.starts_with("private"),
        }
    }

    fn sign_in(&mut self, _task: &TaskId, site: &str, password: &SecretString) -> String {
        format!("typed {} into {site}", password.expose_secret())
    }

    fn forget(&mut self, _task: &TaskId, _site: &str) {}
}

impl Sim {
    pub(super) fn grant_private_site(&mut self, task: &str, site: &str) -> Result<(), Unsupported> {
        work::grant_site(&mut self.coordinator, &TaskId(task.to_owned()), site).map_err(|_| FAILED)
    }

    pub(super) fn browse(
        &mut self,
        device: &str,
        task: &str,
        site: &str,
    ) -> Result<(), Unsupported> {
        self.world
            .browsing
            .insert((device.to_owned(), task.to_owned()));
        let task = TaskId(task.to_owned());
        let home = &mut self.coordinator;
        match work::browse(home, &mut SimBrowser, &task, site) {
            Ok(()) => {}
            Err(BrowserError::SignIn) => {
                return self.world.refuse(&self.home, "sign in");
            }
            Err(_) => return Err(FAILED),
        }
        self.sign_in_through_gate(device, &task, site)
    }

    fn sign_in_through_gate(
        &mut self,
        device: &str,
        task: &TaskId,
        site: &str,
    ) -> Result<(), Unsupported> {
        let peer = self.sender(device)?;
        let effect = format!("sign-in:{}:{site}", task.0);
        let mut journal = self.world.journal(&self.world.home)?;
        permit(&mut journal, SIGN_IN, Permission::Allow).map_err(|_| FAILED)?;
        let operation = Operation {
            actor: device.to_owned(),
            project: "global".to_owned(),
            task: task.0.clone(),
            attempt: "1".to_owned(),
            step: effect.clone(),
            pin: peer.node_key.0.clone(),
            selection: "local".to_owned(),
            action: SIGN_IN.to_owned(),
            command_revision: 1,
            inputs: BTreeMap::new(),
            data_version: "1".to_owned(),
            scope: effect.clone(),
            destination: site.to_owned(),
            policy_revision: policy_revision(&journal, SIGN_IN).map_err(|_| FAILED)?,
            config_revision: 1,
            secrets: BTreeMap::new(),
        };
        let request = Request {
            effect: &effect,
            operation: &operation,
            peer: &peer,
            now: self.now,
        };
        let password = SecretString::from(SECRET.to_owned());
        let home = &mut self.coordinator;
        match work::complete_sign_in(home, &mut journal, &mut SimBrowser, &request, &password) {
            Ok(()) | Err(BrowserError::SignIn) => Ok(()),
            Err(_) => Err(FAILED),
        }
    }

    pub(super) fn control_browser(
        &mut self,
        device: &str,
        action: Action<'_>,
    ) -> Result<bool, Unsupported> {
        match action {
            Action::Take(task) if self.browses(task) => {
                let viewer = self.sender(device)?;
                if self.world.connected(device, &self.home) {
                    refused(&work::take_control(
                        &mut self.coordinator,
                        &TaskId(task.to_owned()),
                        &viewer,
                    ))?;
                }
            }
            Action::Return(task) if self.browses(task) => {
                let viewer = self.sender(device)?;
                if self.world.connected(device, &self.home) {
                    refused(&work::return_control(
                        &mut self.coordinator,
                        &TaskId(task.to_owned()),
                        &viewer,
                    ))?;
                }
            }
            Action::QueueInput(task, text) if self.browses(task) => {
                work::queue_input(&mut self.coordinator, &TaskId(task.to_owned()), text)
                    .map_err(|_| FAILED)?;
            }
            Action::Deliver(task) if self.browses(task) => {
                let typed = work::deliver_input(&mut self.coordinator, &TaskId(task.to_owned()))
                    .map_err(|_| FAILED)?;
                self.world
                    .typed
                    .entry(task.to_owned())
                    .or_default()
                    .extend(typed);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn browses(&self, task: &str) -> bool {
        self.world.browsing.iter().any(|(_, known)| known == task)
    }

    pub(super) fn controller(&self, task: &str) -> Result<Option<String>, Unsupported> {
        if !self.browses(task) {
            return Ok(None);
        }
        let holder = work::browser_holder(&self.coordinator, &TaskId(task.to_owned()))
            .map_err(|_| FAILED)?;
        let name = match holder {
            None => self
                .world
                .browsing
                .iter()
                .find(|(_, known)| known == task)
                .map(|(device, _)| device.clone()),
            Some(key) => self
                .nodes
                .iter()
                .find(|(_, node)| node.transport.local_identity().node_key == key)
                .map(|(name, _)| name.clone()),
        };
        Ok(name)
    }

    pub(super) fn browser_record(
        &self,
        device: &str,
        task: &str,
        cookies: bool,
    ) -> Result<Vec<String>, Unsupported> {
        let hosts: &BTreeSet<(String, String)> = &self.world.browsing;
        if !hosts.contains(&(device.to_owned(), task.to_owned())) {
            return Ok(Vec::new());
        }
        let state =
            work::browser_state(&self.coordinator, &TaskId(task.to_owned())).map_err(|_| FAILED)?;
        Ok(if cookies {
            state.cookies.into_iter().collect()
        } else {
            state.frames.into_iter().map(|(_, frame)| frame).collect()
        })
    }
}

fn refused(outcome: &Result<(), BrowserError>) -> Result<(), Unsupported> {
    match outcome {
        Ok(()) | Err(BrowserError::Refused(_)) => Ok(()),
        Err(_) => Err(FAILED),
    }
}
