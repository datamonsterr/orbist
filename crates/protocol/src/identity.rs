use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{ProtocolError, Role};

const PROOF_DOMAIN: &str = "orbist-identity-v1";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeKey(pub String);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TailnetId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerIdentity {
    pub node_key: NodeKey,
    pub tailnet_id: TailnetId,
    pub device_name: String,
}

#[derive(Debug, Clone, Copy)]
pub struct Transcript<'a> {
    pub nonce: &'a [u8; 32],
    pub identity: &'a PeerIdentity,
    pub role: Role,
}

impl Transcript<'_> {
    fn bytes(&self) -> Result<Vec<u8>, ProtocolError> {
        serde_json::to_vec(&(
            PROOF_DOMAIN,
            self.nonce,
            &self.identity.node_key,
            &self.identity.tailnet_id,
            self.role,
        ))
        .map_err(|error| ProtocolError::Malformed(error.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityProof {
    pub device_key: [u8; 32],
    pub signature: Vec<u8>,
}

impl IdentityProof {
    #[must_use]
    pub fn verifies(&self, transcript: &Transcript<'_>) -> bool {
        let Ok(key) = VerifyingKey::from_bytes(&self.device_key) else {
            return false;
        };
        let Ok(signature) = Signature::from_slice(&self.signature) else {
            return false;
        };
        transcript
            .bytes()
            .is_ok_and(|bytes| key.verify_strict(&bytes, &signature).is_ok())
    }
}

pub struct DeviceKey(SigningKey);

impl DeviceKey {
    pub fn generate() -> Result<Self, ProtocolError> {
        Ok(Self::from_secret(&nonce()?))
    }

    #[must_use]
    pub fn from_secret(secret: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(secret))
    }

    #[must_use]
    pub fn secret(&self) -> [u8; 32] {
        self.0.to_bytes()
    }

    pub fn prove(&self, transcript: &Transcript<'_>) -> Result<IdentityProof, ProtocolError> {
        Ok(IdentityProof {
            device_key: self.0.verifying_key().to_bytes(),
            signature: self.0.sign(&transcript.bytes()?).to_bytes().to_vec(),
        })
    }
}

pub fn nonce() -> Result<[u8; 32], ProtocolError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|error| ProtocolError::Entropy(error.to_string()))?;
    Ok(bytes)
}
