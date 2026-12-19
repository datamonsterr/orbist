use crate::ControlOrder;
use orbist_domain::tasks::AttemptRef;
use serde::{Deserialize, Serialize};

use crate::{
    Access, Advertisement, HomePin, IdentityProof, ProtocolError, ProtocolVersion, Refusal, Role,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Timestamp(pub u64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingAccept {
    pub offer_id: [u8; 32],
    pub secret: [u8; 32],
    pub role: Role,
    pub advertisement: Advertisement,
    pub proof: IdentityProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    pub boot: u64,
    pub sequence: u64,
    pub observed: u64,
    pub revision: u64,
    pub free_mib: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery_percent: Option<u8>,
    #[serde(default)]
    pub external_power: bool,
    #[serde(default)]
    pub celsius: u16,
    pub cores: u32,
    #[serde(default)]
    pub agents: u32,
    #[serde(default)]
    pub builds: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verified_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    pub sequence: u64,
    pub free_slots: u32,
    pub running: Vec<AttemptRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<HealthReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AttemptState {
    Pending,
    Running,
    Completed { output: String },
    Failed { reason: String },
}

impl AttemptState {
    #[must_use]
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Completed { .. } | Self::Failed { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptReport {
    pub attempt: AttemptRef,
    pub state: Option<AttemptState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressStep {
    pub name: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub stage: String,
    pub text: String,
    pub steps: Option<Vec<ProgressStep>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverReport {
    pub command: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum Message {
    WorkPoll(Box<crate::workload::Poll>),
    WorkBatch(Box<crate::workload::Batch>),
    Challenge {
        nonce: [u8; 32],
    },
    Hello {
        role: Role,
        advertisement: Advertisement,
        proof: IdentityProof,
    },
    PairingAccept(PairingAccept),
    Welcome {
        advertisement: Advertisement,
        role: Role,
        generation: u64,
        standbys: Vec<HomePin>,
    },
    NotLeader {
        leader: String,
    },
    Refused {
        reason: Refusal,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Heartbeat(Heartbeat),
    DriversFound {
        drivers: Vec<DriverReport>,
    },
    AssignmentWithdrawn {
        attempt: AttemptRef,
    },
    AssignmentOffer {
        attempt: AttemptRef,
    },
    AssignmentAck {
        attempt: AttemptRef,
        accepted: bool,
    },
    ReconcileRequest {
        attempts: Vec<AttemptRef>,
    },
    ReconcileResponse {
        reports: Vec<AttemptReport>,
    },
    Idle,
    Control(ControlOrder),
    ControlReport {
        id: u64,
        failure: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<String>,
    },
    ProgressRequest {
        attempt: AttemptRef,
        steps: bool,
    },
    ProgressReport {
        attempt: AttemptRef,
        progress: Option<Progress>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    pub version: ProtocolVersion,
    pub message: Message,
}

#[derive(Serialize, Deserialize)]
struct Wire<Body> {
    major: u16,
    minor: u16,
    message: Body,
}

impl Envelope {
    #[must_use]
    pub fn new(message: Message) -> Self {
        Self {
            version: ProtocolVersion::CURRENT,
            message,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        serde_json::to_vec(&Wire {
            major: self.version.major,
            minor: self.version.minor,
            message: &self.message,
        })
        .map_err(|error| ProtocolError::Malformed(error.to_string()))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let malformed = |error: serde_json::Error| ProtocolError::Malformed(error.to_string());
        let wire: Wire<serde_json::Value> = serde_json::from_slice(bytes).map_err(malformed)?;
        Access::View.admit(wire.major)?;
        Ok(Self {
            version: ProtocolVersion {
                major: wire.major,
                minor: wire.minor,
            },
            message: serde_json::from_value(wire.message).map_err(malformed)?,
        })
    }
}
