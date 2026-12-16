use std::{collections::BTreeMap, sync::Arc};

use orbist_fleet::{CONSENT_GATE, Coordinator};
use orbist_protocol::{NodeKey, PeerIdentity, Refusal, Timestamp};
use secrecy::SecretString;

use super::{Vault, VaultError};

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
    #[error("unlock the credential vault")]
    Locked,
    #[error("no such secret is held here")]
    Unknown,
}

#[derive(Debug, Default)]
pub struct Custodian {
    secrets: BTreeMap<String, SecretString>,
    history: Vec<Disclosure>,
    vault: Option<Arc<dyn Vault>>,
}

impl Custodian {
    #[must_use]
    pub fn backed_by(vault: Arc<dyn Vault>) -> Self {
        Self {
            vault: Some(vault),
            ..Self::default()
        }
    }

    pub fn keep(&mut self, name: &str, secret: SecretString) -> Result<(), VaultError> {
        if let Some(vault) = &self.vault {
            vault.store(name, &secret)?;
            self.secrets.remove(name);
        } else {
            self.hold(name, secret);
        }
        Ok(())
    }

    pub fn forget(&mut self, name: &str) -> Result<(), VaultError> {
        if let Some(vault) = &self.vault {
            vault.remove(name)?;
        }
        self.secrets.remove(name);
        Ok(())
    }

    pub fn hold(&mut self, name: &str, secret: SecretString) {
        self.secrets.insert(name.to_owned(), secret);
    }

    pub(super) fn redeem(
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
        if let Some(vault) = &self.vault {
            self.secrets.remove(&handle.secret);
            let stored = vault
                .load(&handle.secret)
                .map_err(|_| CustodyError::Locked)?
                .ok_or(CustodyError::Unknown)?;
            self.secrets.insert(handle.secret.clone(), stored);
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
