use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};

use super::scrub::{Scrubbed, Scrubber};
use crate::journal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Harness {
    Claude,
    Codex,
    Antigravity,
    Cursor,
    Grok,
    Pi,
}

impl Harness {
    pub const ALL: [Self; 6] = [
        Self::Claude,
        Self::Codex,
        Self::Antigravity,
        Self::Cursor,
        Self::Grok,
        Self::Pi,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    Subscription,
    Key,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub version: String,
    pub methods: Vec<Method>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Authentication {
    Identity(String),
    Cancelled,
    Failed(String),
}

pub trait Host {
    fn probe(&mut self, harness: Harness) -> Option<Probe>;

    fn authenticate(&mut self, harness: Harness, method: Method) -> Authentication;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignIn {
    pub harness: Harness,
    pub method: Method,
    pub identity: String,
    pub version: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("the harness is not installed on this host")]
    Missing,
    #[error("this host does not support that sign-in method")]
    Unsupported,
    #[error("sign-in was cancelled")]
    Cancelled,
    #[error("sign-in failed")]
    Failed(Scrubbed),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

const PREFIX: &str = "sign-in/";

pub fn connect(
    journal: &mut impl Durable,
    host: &mut impl Host,
    scrubber: &Scrubber,
    harness: Harness,
    method: Method,
) -> Result<SignIn, SignInError> {
    let probe = host.probe(harness).ok_or(SignInError::Missing)?;
    if !probe.methods.contains(&method) {
        return Err(SignInError::Unsupported);
    }
    let sign_in = match host.authenticate(harness, method) {
        Authentication::Identity(identity) => SignIn {
            harness,
            method,
            identity,
            version: probe.version,
        },
        Authentication::Cancelled => return Err(SignInError::Cancelled),
        Authentication::Failed(reason) => {
            return Err(SignInError::Failed(scrubber.text(&reason)));
        }
    };
    // One record per account so a harness can hold several. Replace the same
    // account's earlier record, including the legacy one-per-harness key.
    let key = format!("{PREFIX}{}/{}", harness as u8, sign_in.identity);
    let mut changes: Vec<_> = journal
        .records_with_prefix(orbist_store::Scope::Engine, PREFIX)?
        .into_iter()
        .filter(|record| {
            record.key != key
                && serde_json::from_value::<SignIn>(record.value.clone())
                    .is_ok_and(|held| held.harness == harness && held.identity == sign_in.identity)
        })
        .map(|record| journal::delete(record.key))
        .collect();
    changes.push(journal::put(key, &sign_in)?);
    journal.record(&changes)?;
    orbist_trace::event!("account.connected", "harness": harness, "account": orbist_protocol::account::mask_account(&sign_in.identity));
    Ok(sign_in)
}

pub fn sign_ins(journal: &impl Durable) -> Result<Vec<SignIn>, ReplicaError> {
    let mut connected: Vec<SignIn> = journal::scan(journal, PREFIX)?;
    connected.sort_by_key(|sign_in| sign_in.harness);
    Ok(connected)
}
