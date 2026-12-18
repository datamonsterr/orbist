mod cloudflare;
mod docker;
mod hosted;
mod http;
mod ledger;
mod local;
mod managed;
mod migration;
mod oidc;
mod provider;
mod remote;
mod secrets;
mod wire;
mod witness;
pub use cloudflare::*;
pub use docker::*;
pub use http::*;
pub use ledger::*;
pub use local::*;
pub use managed::*;
pub use migration::*;
pub use oidc::*;
pub use provider::*;
pub use secrets::*;
use serde::{Deserialize, Serialize};
pub use wire::*;
pub use witness::*;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    #[default]
    Online,
    Privacy,
    Offline,
}

impl NetworkMode {
    pub fn send<T>(
        self,
        endpoint: ProviderKind,
        send: impl FnOnce() -> Result<T, Reason>,
    ) -> Result<T, Reason> {
        orbist_trace::skip!("Pure network-mode gate; callers trace blocked paths");
        match (self, endpoint) {
            (Self::Offline, _) => Err(Reason::Offline),
            (Self::Privacy, ProviderKind::OrbistManaged) => Err(Reason::Denied),
            _ => send(),
        }
    }

    #[must_use]
    pub const fn allows_network(self) -> bool {
        orbist_trace::skip!("Pure check for outbound network access");
        !matches!(self, Self::Offline)
    }

    #[must_use]
    pub const fn allows_orbist_service(self) -> bool {
        orbist_trace::skip!("Pure check for Orbist-operated service access");
        matches!(self, Self::Online)
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize,
)]
#[error("{self:?}")]
pub enum Reason {
    #[error("Managed {0:?} limit reached")]
    Full(Resource),
    FairUse,
    MissingScope(Binding),
    Invalid,
    Offline,
    Denied,
    Paid,
    Unsupported,
    Stale,
    Conflict,
    Locked,
    Corrupt,
    Unavailable,
    Incompatible,
}

impl From<rusqlite::Error> for Reason {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64")]
pub struct Id(u64);
impl Id {
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
    pub fn new(n: u64) -> Result<Self, Reason> {
        if n == 0 || n > i64::MAX as u64 {
            return Err(Reason::Invalid);
        }
        Ok(Self(n))
    }
}
impl TryFrom<u64> for Id {
    type Error = Reason;
    fn try_from(n: u64) -> Result<Self, Reason> {
        Self::new(n)
    }
}
impl Default for Id {
    fn default() -> Self {
        Self(1)
    }
}

fn check(bytes: &[u8]) -> Result<(), Reason> {
    if bytes.is_empty() || bytes.len() > 16 * 1024 * 1024 {
        return Err(Reason::Invalid);
    }
    Ok(())
}

mod envelope;
mod identity;
mod relay;
pub use envelope::*;
pub use identity::*;
pub use relay::*;
