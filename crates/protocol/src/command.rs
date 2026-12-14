use orbist_domain::{projects::NavigationTarget, tasks::AttemptRef};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RequestId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum Capture {
    Typed(String),
    Spoken(String),
    Silence,
    FailedTranscription { partial: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum Command {
    SaveDraft {
        target: NavigationTarget,
        text: String,
    },
    Ask {
        request: RequestId,
        target: NavigationTarget,
        capture: Capture,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    pub effect: String,
    pub attempt: AttemptRef,
    pub generation: u64,
}
