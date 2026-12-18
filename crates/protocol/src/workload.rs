use orbist_domain::tasks::AttemptRef;
use orbist_remote::{control::Report, handoff::HandoffManifest};
use serde::{Deserialize, Serialize};

use crate::NodeKey;

pub const EXECUTION: &str = "provider-work-v1";
pub const BUSY_CHECKOUT: &str = "busy-checkout";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub project: u64,
    pub repository: String,
    pub revision: u64,
    pub driver: String,
    pub account: String,
    pub grants: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunLimits {
    pub silence: u64,
    pub no_progress: u64,
    pub wall_clock: Option<u64>,
    pub context: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<RunLimits>,
    pub attempt: AttemptRef,
    pub origin: String,
    pub worker: NodeKey,
    pub profile: Profile,
    pub prompt: String,
    pub instructions: Vec<String>,
    pub handoff: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Started {
    pub machine: String,
    pub driver: String,
    pub version: Option<String>,
    pub model: Option<String>,
    pub options: Vec<String>,
    pub masked_account: String,
    pub permission: String,
    pub revision: u64,
    pub workspace: String,
    pub at_ms: u64,
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub report: Report,
    pub started: Option<Started>,
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub attempt: AttemptRef,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Transfer {
    Probe {
        id: String,
        profile: Profile,
    },
    Have {
        id: String,
        commits: Vec<String>,
    },
    Export {
        id: String,
        source: AttemptRef,
        commits: Vec<String>,
    },
    Manifest {
        manifest: Box<HandoffManifest>,
        changes: Vec<String>,
    },
    Fetch {
        id: String,
        index: u32,
    },
    Chunk {
        id: String,
        index: u32,
        base64: String,
    },
    Import {
        attempt: AttemptRef,
        profile: Profile,
        manifest: Box<HandoffManifest>,
    },
    Restored {
        id: String,
        sha256: String,
    },
    Confirmed {
        id: String,
    },
    Blocked {
        id: String,
        reason: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        busy: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    pub generation: u64,
    pub profiles: Vec<Profile>,
    pub observed_ms: u64,
    pub capacity: u32,
    pub event: Option<Event>,
    pub transfer: Option<Transfer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub generation: u64,
    pub receipt: Option<Receipt>,
    pub order: Option<Order>,
    pub stops: Vec<AttemptRef>,
    pub transfer: Option<Transfer>,
}

impl Transfer {
    #[must_use]
    pub fn for_peer(mut self, names_busy_runs: bool) -> Self {
        orbist_trace::skip!("Pure wire adaptation; the device records the exchange");
        if let Self::Blocked { busy, .. } = &mut self
            && !names_busy_runs
        {
            busy.clear();
        }
        self
    }
}
