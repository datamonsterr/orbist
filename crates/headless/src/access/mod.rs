mod custody;

use anyhow::{Result, ensure};
use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use orbist_engine::execution::{Lease, import_login, lease, login};
use orbist_fleet::{Coordinator, Durable};
use orbist_protocol::{PairingOffer, PeerIdentity, Role, Timestamp, nonce};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub use custody::{Delegation, Outcome, Placement, current, reconcile, revoke, transfer};

pub struct Invite {
    home: PeerIdentity,
    target: PeerIdentity,
    role: Role,
    expires: Timestamp,
    phrase: String,
}

impl Invite {
    pub fn new(
        home: &Coordinator,
        target: PeerIdentity,
        role: Role,
        expires: Timestamp,
    ) -> Result<Self> {
        ensure!(
            target.tailnet_id == home.identity().tailnet_id
                && !target.node_key.0.trim().is_empty()
                && !target.device_name.trim().is_empty(),
            "invalid target"
        );
        let digest = Sha256::digest(serde_json::to_vec(&(
            nonce()?,
            home.identity(),
            &target,
            role,
            expires,
        ))?);
        let phrase = format!(
            "{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}",
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5]
        );
        Ok(Self {
            home: home.identity().clone(),
            target,
            role,
            expires,
            phrase,
        })
    }

    #[must_use]
    pub fn phrase(&self) -> String {
        self.phrase.clone()
    }

    pub fn confirm(
        self,
        home: &mut Coordinator,
        observed: &PeerIdentity,
        role: Role,
        phrase: &str,
        approved: bool,
        now: Timestamp,
    ) -> Result<PairingOffer> {
        ensure!(
            approved
                && home.identity() == &self.home
                && observed == &self.target
                && role == self.role
                && phrase == self.phrase
                && now.max(home.now()) < self.expires,
            "invitation refused"
        );
        Ok(home.issue_offer_to(
            &self.target.device_name,
            self.role,
            self.expires,
            Some(self.target.node_key),
        )?)
    }
}

#[derive(Clone, Copy, Serialize)]
pub enum Flow {
    Browser,
    Device,
}

pub struct RemoteLogin<'a> {
    flow: Flow,
    provider: &'a str,
    account: &'a str,
    target: &'a str,
    screen: &'a [u8],
    expires: u64,
    challenge: Option<[u8; 32]>,
}

impl<'a> RemoteLogin<'a> {
    pub fn new(
        flow: Flow,
        provider: &'a str,
        account: &'a str,
        target: &'a str,
        screen: &'a [u8],
        expires: u64,
    ) -> Result<Self> {
        ensure!(
            [provider, account, target]
                .iter()
                .all(|s| !s.trim().is_empty())
                && screen.len() == 32,
            "invalid login"
        );
        Ok(Self {
            flow,
            provider,
            account,
            target,
            screen,
            expires,
            challenge: Some(nonce()?),
        })
    }

    pub fn challenge(&self) -> Result<Vec<u8>> {
        let nonce = self
            .challenge
            .ok_or_else(|| anyhow::anyhow!("cancelled login"))?;
        Ok(serde_json::to_vec(&(
            "orbist-login-v1",
            nonce,
            self.flow,
            self.provider,
            self.account,
            self.target,
            self.expires,
        ))?)
    }

    pub fn cancel(&mut self) {
        self.challenge = None;
    }

    pub fn complete(
        self,
        db: &mut impl Durable,
        account: &str,
        target: &str,
        proof: &[u8],
        now: u64,
    ) -> Result<Lease> {
        ensure!(
            now < self.expires && account == self.account && target == self.target,
            "login mismatch or expired"
        );
        UnparsedPublicKey::new(&ED25519, self.screen).verify(&self.challenge()?, proof)?;
        ensure!(
            lease(db, account)?.is_none() && login(db, account)?.is_none(),
            "account already enrolled"
        );
        custody::atomic(db, |tx| {
            let bound = import_login(tx, account, self.provider, target, "rotating OAuth")?;
            current(tx, &bound)?;
            Ok(bound)
        })
    }
}
