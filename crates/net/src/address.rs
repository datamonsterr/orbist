use std::{collections::BTreeMap, net::SocketAddr, time::Duration};

use orbist_protocol::{NodeKey, PeerIdentity, nonce};

use crate::{Connection, NetError, Transport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PathKind {
    Lan,
    Ssh,
    Tailscale,
    Relay,
}

#[derive(Debug)]
pub struct AddressBook {
    timeout: Duration,
    verified: BTreeMap<(NodeKey, PathKind), SocketAddr>,
}

impl AddressBook {
    #[must_use]
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            verified: BTreeMap::new(),
        }
    }

    pub async fn verify<T: Transport>(
        &mut self,
        transport: &T,
        kind: PathKind,
        address: SocketAddr,
        pinned: &PeerIdentity,
        allowed: &[PathKind],
    ) -> Result<(), NetError> {
        let key = (pinned.node_key.clone(), kind);
        self.verified.remove(&key);
        if !allowed.contains(&kind) {
            return Err(NetError::PathNotAllowed(kind));
        }
        let challenge = nonce()?.to_vec();
        let exchange = async {
            let mut connection = transport.connect(address, pinned).await?;
            connection.send(challenge.clone()).await?;
            connection.receive().await
        };
        let answer = tokio::time::timeout(self.timeout, exchange)
            .await
            .map_err(|_| NetError::TimedOut)??;
        if answer != challenge {
            return Err(NetError::TimedOut);
        }
        self.verified.insert(key, address);
        Ok(())
    }

    #[must_use]
    pub fn reachable(&self, node: &NodeKey, allowed: &[PathKind]) -> Vec<(PathKind, SocketAddr)> {
        self.verified
            .iter()
            .filter(|((key, kind), _)| key == node && allowed.contains(kind))
            .map(|((_, kind), address)| (*kind, *address))
            .collect()
    }
}
