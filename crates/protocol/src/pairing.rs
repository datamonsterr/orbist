use std::{net::SocketAddr, str::FromStr};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

use crate::{PeerIdentity, ProtocolError, Role, Timestamp};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomePin {
    pub identity: PeerIdentity,
    pub address: SocketAddr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingOffer {
    pub offer_id: [u8; 32],
    pub secret: [u8; 32],
    pub device_name: String,
    pub role: Role,
    pub expires_at: Timestamp,
    pub home: HomePin,
}

impl PairingOffer {
    pub fn to_token(&self) -> Result<String, ProtocolError> {
        serde_json::to_vec(self)
            .map(|json| URL_SAFE_NO_PAD.encode(json))
            .map_err(|error| ProtocolError::Malformed(error.to_string()))
    }
}

impl FromStr for PairingOffer {
    type Err = ProtocolError;

    fn from_str(token: &str) -> Result<Self, Self::Err> {
        let invalid = || ProtocolError::Malformed("invalid pairing token".into());
        let json = URL_SAFE_NO_PAD
            .decode(token.trim())
            .map_err(|_| invalid())?;
        serde_json::from_slice(&json).map_err(|_| invalid())
    }
}
