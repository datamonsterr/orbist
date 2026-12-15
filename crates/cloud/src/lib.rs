mod ledger;
mod migration;
mod provider;
pub use ledger::*;
pub use migration::*;
pub use provider::*;
use serde::{Deserialize, Serialize};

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
pub use envelope::*;
pub use identity::*;
