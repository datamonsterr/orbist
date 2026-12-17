use orbist_domain::tasks::AttemptRef;
use serde::{Deserialize, Serialize};

use crate::{NodeKey, workload::Started};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    #[default]
    Auto,
    Here,
    Worker(NodeKey),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Participation {
    #[default]
    Automatic,
    ExplicitOnly,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Learning {
        enabled: bool,
    },
    LivingSpec {
        project: u64,
        enabled: bool,
    },
    Place {
        project: u64,
        placement: Placement,
    },
    Participate {
        worker: NodeKey,
        mode: Participation,
    },
    Cancel {
        id: String,
    },
    Stop {
        attempt: AttemptRef,
    },
    StopTree {
        attempt: AttemptRef,
    },
    PreviewMove {
        attempt: AttemptRef,
        worker: NodeKey,
    },
    ConfirmMove {
        id: String,
    },
    PreviewRetirement {
        worker: NodeKey,
    },
    Retire {
        worker: NodeKey,
    },
    AbortRetirement {
        worker: NodeKey,
    },
    EmergencyRevoke {
        worker: NodeKey,
        reason: String,
    },
    ReviewHost {
        id: String,
        allow: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: u64,
    pub living_spec: bool,
    pub placement: Placement,
    pub local_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worker {
    pub id: NodeKey,
    pub name: String,
    pub mode: Participation,
    pub projects: Vec<u64>,
    pub last_contact_ms: u64,
    pub observed_ms: u64,
    pub free_slots: u32,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub id: AttemptRef,
    pub project: u64,
    pub active: bool,
    pub movable: bool,
    pub worker: NodeKey,
    pub state: String,
    pub reason: String,
    pub started: Option<Started>,
    pub origin: String,
    pub pending_children: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub blocked: bool,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeviceControlView {
    UpdateWaiting { version: String },
    UpdateSent { version: String },
    UpdateDone { version: String },
    UpdateFailed { version: String, reason: String },
    RestartWaiting,
    RestartSent,
    RestartDone,
    RestartFailed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceView {
    pub node: NodeKey,
    pub name: String,
    pub role: crate::Role,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<String>,
    #[serde(default)]
    pub control_supported: bool,
    #[serde(default)]
    pub restart_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<DeviceControlView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElectionView {
    pub deposed: String,
    pub votes: Vec<String>,
    pub won: bool,
    pub required: usize,
    #[serde(default)]
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeMoveView {
    pub id: String,
    pub source: String,
    pub target: String,
    pub step: u8,
    pub stage: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<crate::ProgressStep>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandbyView {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub phone_routes: std::collections::BTreeMap<String, (String, Vec<std::net::SocketAddr>)>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active: String,
    #[serde(default)]
    pub commit_index: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_confirmed_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standby: Option<String>,
    #[serde(default)]
    pub standby_behind: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness_reachable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub election: Option<ElectionView>,
    #[serde(default)]
    pub contested: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    pub learning: bool,
    pub projects: Vec<Project>,
    pub workers: Vec<Worker>,
    pub attempts: Vec<Attempt>,
    pub proposals: Vec<Proposal>,
    pub authority: Option<u64>,
    pub last_confirmed_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting_for_copy: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub home_address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_device: Option<(NodeKey, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<DeviceView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standby: Option<StandbyView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_move: Option<HomeMoveView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takeover_id: Option<String>,
}

impl View {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        orbist_trace::skip!("Pure serde predicate over an in-memory view");
        *self == Self::default()
    }
}
