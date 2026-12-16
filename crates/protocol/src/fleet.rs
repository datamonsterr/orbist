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
}

impl View {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        orbist_trace::skip!("Pure serde predicate over an in-memory view");
        *self == Self::default()
    }
}
