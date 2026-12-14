use std::collections::BTreeSet;

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::Refusal;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

use crate::{
    execution::{Refused, Request, Scrubber, perform},
    journal,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub frame: String,
    pub needs_sign_in: bool,
}

pub trait Browser {
    fn load(&mut self, task: &TaskId, site: &str) -> Page;

    fn sign_in(&mut self, task: &TaskId, site: &str, password: &SecretString) -> String;

    fn forget(&mut self, task: &TaskId, site: &str);
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BrowserState {
    pub cookies: BTreeSet<String>,
    pub frames: Vec<(String, String)>,
    granted: BTreeSet<String>,
    pending: BTreeSet<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum BrowserError {
    #[error("sign in")]
    SignIn,
    #[error("the sign-in page could not be shown safely")]
    Unscrubbable,
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Gate(#[from] Refused),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn key(task: &TaskId) -> String {
    format!("browser/{}", task.0)
}

pub fn browser_state(home: &Coordinator, task: &TaskId) -> Result<BrowserState, ReplicaError> {
    Ok(journal::get(home, &key(task))?.unwrap_or_default())
}

fn store(home: &mut Coordinator, task: &TaskId, state: &BrowserState) -> Result<(), BrowserError> {
    let change = journal::put(key(task), state)?;
    Ok(home.commit_with(None, &[change])?)
}

pub fn grant_site(home: &mut Coordinator, task: &TaskId, site: &str) -> Result<(), BrowserError> {
    let mut state = browser_state(home, task)?;
    state.granted.insert(site.to_owned());
    store(home, task, &state)
}

pub fn revoke_site(
    home: &mut Coordinator,
    browser: &mut impl Browser,
    task: &TaskId,
    site: &str,
) -> Result<(), BrowserError> {
    let mut state = browser_state(home, task)?;
    state.granted.remove(site);
    state.pending.remove(site);
    state.cookies.remove(site);
    state.frames.retain(|(shown, _)| shown != site);
    store(home, task, &state)?;
    browser.forget(task, site);
    Ok(())
}

pub fn browse(
    home: &mut Coordinator,
    browser: &mut impl Browser,
    task: &TaskId,
    site: &str,
) -> Result<(), BrowserError> {
    let mut state = browser_state(home, task)?;
    let page = browser.load(task, site);
    if page.needs_sign_in && !state.cookies.contains(site) {
        if !state.granted.contains(site) {
            return Err(BrowserError::SignIn);
        }
        state.pending.insert(site.to_owned());
    }
    state.frames.push((site.to_owned(), page.frame));
    store(home, task, &state)
}

pub fn complete_sign_in(
    home: &mut Coordinator,
    journal: &mut impl Durable,
    browser: &mut impl Browser,
    request: &Request<'_>,
    password: &SecretString,
) -> Result<(), BrowserError> {
    let task = &TaskId(request.operation.task.clone());
    let site = request.operation.destination.as_str();
    let mut state = browser_state(home, task)?;
    if !state.pending.remove(site) || !state.granted.contains(site) {
        return Err(BrowserError::SignIn);
    }
    let scrubber = Scrubber::new([SecretString::from(password.expose_secret().to_owned())])
        .map_err(|_| BrowserError::Unscrubbable)?;
    let shown = perform(journal, home, request, || {
        let frame = browser.sign_in(task, site, password);
        let masked = scrubber.text(&frame);
        masked.value().as_str().unwrap_or_default().to_owned()
    })?;
    state.frames.push((site.to_owned(), shown));
    state.cookies.insert(site.to_owned());
    store(home, task, &state)
}
