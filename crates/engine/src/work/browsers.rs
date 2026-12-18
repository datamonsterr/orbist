use std::collections::BTreeSet;

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{NodeKey, PeerIdentity, Refusal};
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
    pub granted: BTreeSet<String>,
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

#[derive(Debug, Default, Serialize, Deserialize)]
struct Control {
    holder: Option<String>,
    epoch: u64,
    queued: Vec<(u64, String)>,
}

fn control_key(task: &TaskId) -> String {
    format!("control/{}", task.0)
}

fn control(home: &Coordinator, task: &TaskId) -> Result<Control, ReplicaError> {
    Ok(journal::get(home, &control_key(task))?.unwrap_or_default())
}

fn keep(home: &mut Coordinator, task: &TaskId, control: &Control) -> Result<(), BrowserError> {
    let change = journal::put(control_key(task), control)?;
    Ok(home.commit_with(None, &[change])?)
}

fn person(home: &Coordinator, viewer: &PeerIdentity) -> Result<String, BrowserError> {
    if viewer != home.identity() {
        home.confirms(viewer)?;
    }
    Ok(viewer.node_key.0.clone())
}

pub fn browser_holder(home: &Coordinator, task: &TaskId) -> Result<Option<NodeKey>, ReplicaError> {
    Ok(control(home, task)?.holder.map(NodeKey))
}

pub fn take_control(
    home: &mut Coordinator,
    task: &TaskId,
    viewer: &PeerIdentity,
) -> Result<(), BrowserError> {
    let viewer = person(home, viewer)?;
    let mut state = control(home, task)?;
    if state
        .holder
        .as_ref()
        .is_some_and(|holder| *holder != viewer)
    {
        return Err(Refusal::OutOfScope.into());
    }
    state.holder = Some(viewer);
    state.epoch += 1;
    state.queued.clear();
    keep(home, task, &state)
}

pub fn return_control(
    home: &mut Coordinator,
    task: &TaskId,
    viewer: &PeerIdentity,
) -> Result<(), BrowserError> {
    let viewer = person(home, viewer)?;
    let mut state = control(home, task)?;
    if state.holder.as_ref() != Some(&viewer) {
        return Err(Refusal::OutOfScope.into());
    }
    state.holder = None;
    state.epoch += 1;
    keep(home, task, &state)
}

pub fn queue_input(home: &mut Coordinator, task: &TaskId, text: &str) -> Result<(), BrowserError> {
    let mut state = control(home, task)?;
    if state.holder.is_none() {
        state.queued.push((state.epoch, text.to_owned()));
        keep(home, task, &state)?;
    }
    Ok(())
}

pub fn deliver_input(home: &mut Coordinator, task: &TaskId) -> Result<Vec<String>, BrowserError> {
    let mut state = control(home, task)?;
    let queued = std::mem::take(&mut state.queued);
    let current = state.holder.is_none().then_some(state.epoch);
    keep(home, task, &state)?;
    Ok(queued
        .into_iter()
        .filter(|(epoch, _)| Some(*epoch) == current)
        .map(|(_, text)| text)
        .collect())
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
    orbist_trace::skip!("Pages may contain private data");
    if page.needs_sign_in {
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
    orbist_trace::skip!("Browser sign-in output must stay private");
    if shown.is_empty() {
        return Err(BrowserError::SignIn);
    }
    state.frames.push((site.to_owned(), shown));
    state.cookies.insert(site.to_owned());
    store(home, task, &state)
}
