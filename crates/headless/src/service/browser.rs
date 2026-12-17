mod cdp;
#[cfg(all(unix, any(test, feature = "testing")))]
mod fixture;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use cdp::Chrome;
use orbist_domain::tasks::TaskId;
use orbist_engine::{
    execution::{self, Request},
    work::{self, Browser, Page},
};
use orbist_fleet::Coordinator;
use orbist_policy::{Operation, Permission};
use orbist_protocol::{
    LocalReply,
    local::{BrowserAction as Action, BrowserFrame},
};
use secrecy::{ExposeSecret, SecretString};
use serde_json::json;
use std::{collections::HashMap, path::Path};
use url::Url;

fn origin(address: &str) -> Option<String> {
    orbist_trace::skip!("URLs may include credentials");
    let url = Url::parse(address).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.origin().ascii_serialization())
}

#[derive(Default)]
pub(super) struct Sessions(HashMap<String, Chrome>);

impl Browser for Sessions {
    fn load(&mut self, task: &TaskId, _: &str) -> Page {
        orbist_trace::skip!("Only a fixed marker can enter the replicated journal");
        Page {
            frame: "opened".into(),
            needs_sign_in: self.0.contains_key(&task.0),
        }
    }

    fn forget(&mut self, task: &TaskId, site: &str) {
        orbist_trace::skip!("Dropping the browser also removes its temporary profile");
        if self.0.get(&task.0).is_some_and(|page| page.site == site) {
            self.0.remove(&task.0);
        }
    }

    fn sign_in(&mut self, task: &TaskId, _: &str, password: &SecretString) -> String {
        orbist_trace::skip!("Never record browser credentials or CDP payloads");
        let Some(page) = self.0.get_mut(&task.0) else {
            return String::new();
        };
        if page.snapshot(None).is_ok_and(|frame| frame.password)
            && page
                .call("Input.insertText", json!({"text":password.expose_secret()}))
                .is_ok()
        {
            "entered".into()
        } else {
            String::new()
        }
    }
}

impl Sessions {
    pub(super) fn handle(
        &mut self,
        home: &mut Coordinator,
        data: &Path,
        key: String,
        action: Action,
    ) -> LocalReply {
        let polling = matches!(action, Action::Frame);
        let result = self.apply(home, data, &TaskId(key), action);
        if !polling {
            orbist_trace::event!("browser.action","ok":result.is_ok());
        }
        match result {
            Ok(frame) => LocalReply::Output(json!(frame)),
            Err(_) => {
                super::refused(&"Browser unavailable. Check Chromium, site grant and control.")
            }
        }
    }

    fn apply(
        &mut self,
        home: &mut Coordinator,
        data: &Path,
        task: &TaskId,
        action: Action,
    ) -> Result<BrowserFrame> {
        orbist_trace::skip!("The caller records success without addresses or human input");
        let viewer = home.identity().clone();
        let holder = work::browser_holder(home, task)?;
        let held = holder.as_ref() == Some(&viewer.node_key);
        match action {
            Action::Grant(url) => work::grant_site(home, task, &origin(&url).context("site")?)?,
            Action::Revoke(site) => {
                work::revoke_site(home, self, task, &site)?;
                if held && !self.0.contains_key(&task.0) {
                    work::return_control(home, task, &viewer)?;
                }
            }
            Action::Open(url) => {
                let site = origin(&url).context("site")?;
                ensure!(
                    work::browser_state(home, task)?.granted.contains(&site),
                    "grant required"
                );
                if self.0.get(&task.0).is_none_or(|page| page.site != site) {
                    self.0.insert(task.0.clone(), Chrome::launch(&site)?);
                }
                let page = self.0.get_mut(&task.0).context("session")?;
                let result = page.call("Page.navigate", json!({"url":url}))?;
                ensure!(result.get("errorText").is_none(), "navigation refused");
                work::browse(home, self, task, &site)?;
            }
            Action::Take => {
                ensure!(self.0.contains_key(&task.0), "closed");
                work::take_control(home, task, &viewer)?;
            }
            Action::Return => work::return_control(home, task, &viewer)?,
            Action::Frame => {}
            Action::SignIn(password) => {
                ensure!(held, "take control");
                let site = self.0.get(&task.0).context("session")?.site.clone();
                self.enter(home, data, task, &site, &password.into())?;
            }
            Action::Click(index) => {
                ensure!(held, "take control");
                self.0
                    .get_mut(&task.0)
                    .context("session")?
                    .snapshot(Some(index))?;
            }
            Action::Input(_) | Action::AgentInput(_) => {
                let agent = matches!(action, Action::AgentInput(_));
                ensure!(if agent { holder.is_none() } else { held }, "control");
                let (Action::Input(text) | Action::AgentInput(text)) = action else {
                    unreachable!()
                };
                let page = self.0.get_mut(&task.0).context("session")?;
                ensure!(!page.snapshot(None)?.password, "use sign-in");
                if agent {
                    // Persist the delivery epoch only. Text never enters the journal.
                    work::queue_input(home, task, "insert")?;
                    ensure!(!work::deliver_input(home, task)?.is_empty(), "stale input");
                }
                page.call("Input.insertText", json!({"text":text}))?;
            }
        }
        let grants = work::browser_state(home, task)?.granted;
        let mut frame = if let Some(page) = self
            .0
            .get_mut(&task.0)
            .filter(|page| grants.contains(&page.site))
        {
            page.snapshot(None)?
        } else {
            BrowserFrame::default()
        };
        frame.held = work::browser_holder(home, task)?.as_ref() == Some(&viewer.node_key);
        frame.grants = grants.into_iter().collect();
        Ok(frame)
    }

    fn enter(
        &mut self,
        home: &mut Coordinator,
        data: &Path,
        task: &TaskId,
        site: &str,
        password: &SecretString,
    ) -> Result<()> {
        orbist_trace::skip!("Only the sign-in effect marker belongs in durable storage");
        let mut journal = orbist_store::Store::open(&data.join("browser.redb"))?;
        let action = "browser.sign-in";
        execution::permit(&mut journal, action, Permission::Allow)?;
        let effect =
            base16ct::lower::encode_string(&getrandom::u64().ok().context("random")?.to_be_bytes());
        let peer = home.identity().clone();
        let operation = Operation {
            actor: "owner".into(),
            project: "global".into(),
            task: task.0.clone(),
            attempt: "1".into(),
            step: effect.clone(),
            pin: peer.node_key.0.clone(),
            selection: "local".into(),
            action: action.into(),
            command_revision: 1,
            inputs: Default::default(),
            data_version: "1".into(),
            scope: effect.clone(),
            destination: site.into(),
            policy_revision: execution::policy_revision(&journal, action)?,
            config_revision: 1,
            secrets: Default::default(),
        };
        work::complete_sign_in(
            home,
            &mut journal,
            self,
            &Request {
                effect: &effect,
                operation: &operation,
                peer: &peer,
                now: 0,
            },
            password,
        )?;
        Ok(())
    }
}
