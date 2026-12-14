use std::collections::BTreeMap;

use orbist_protocol::{NodeKey, PeerIdentity, Refusal, Timestamp};
use secrecy::SecretString;

use crate::Coordinator;

pub const CONSENT_GATE: &str = "consent-gate";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handle {
    pub secret: String,
    pub recipient: NodeKey,
    pub scope: String,
    pub expires_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disclosure {
    pub node: NodeKey,
    pub secret: String,
    pub scope: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CustodyError {
    #[error("the peer cannot enforce the consent gate")]
    Gate,
    #[error("the peer belongs to another tailnet")]
    Tailnet,
    #[error("the peer is not the confirmed recipient")]
    Enrollment,
    #[error("the handle belongs to another task")]
    Scope,
    #[error("the handle expired")]
    Expired,
    #[error("no such secret is held here")]
    Unknown,
}

#[derive(Debug, Default)]
pub struct Custodian {
    secrets: BTreeMap<String, SecretString>,
    history: Vec<Disclosure>,
}

impl Custodian {
    pub fn hold(&mut self, name: &str, secret: SecretString) {
        self.secrets.insert(name.to_owned(), secret);
    }

    pub fn redeem(
        &mut self,
        home: &Coordinator,
        peer: &PeerIdentity,
        handle: &Handle,
        scope: &str,
        now: Timestamp,
    ) -> Result<&SecretString, CustodyError> {
        home.confirms(peer).map_err(|refusal| match refusal {
            Refusal::ForeignTailnet => CustodyError::Tailnet,
            _ => CustodyError::Enrollment,
        })?;
        if peer.node_key != handle.recipient {
            return Err(CustodyError::Enrollment);
        }
        if !home.capabilities(&peer.node_key).contains(CONSENT_GATE) {
            return Err(CustodyError::Gate);
        }
        if scope != handle.scope {
            return Err(CustodyError::Scope);
        }
        if now >= handle.expires_at {
            return Err(CustodyError::Expired);
        }
        let secret = self
            .secrets
            .get(&handle.secret)
            .ok_or(CustodyError::Unknown)?;
        self.history.push(Disclosure {
            node: peer.node_key.clone(),
            secret: handle.secret.clone(),
            scope: handle.scope.clone(),
        });
        Ok(secret)
    }

    #[must_use]
    pub fn history(&self) -> &[Disclosure] {
        &self.history
    }
}
