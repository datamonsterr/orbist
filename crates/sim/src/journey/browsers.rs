use std::collections::BTreeSet;

use orbist_domain::tasks::TaskId;
use orbist_engine::work::{self, Browser, BrowserError, Page};
use secrecy::{ExposeSecret, SecretString};

use super::Unsupported;
use crate::{
    Sim,
    world::{FAILED, SECRET},
};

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
        let password = SecretString::from(SECRET.to_owned());
        match work::complete_sign_in(home, &mut SimBrowser, &task, site, &password) {
            Ok(()) | Err(BrowserError::SignIn) => Ok(()),
            Err(_) => Err(FAILED),
        }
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
