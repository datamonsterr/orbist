use orbist_domain::projects::NavigationTarget;
use serde::{Deserialize, Serialize};

use crate::{CardView, CrewStatus, PinnedNoteView, TurnView};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneSystem {
    Ios,
    Android,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Photo {
    pub data: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushService {
    #[default]
    Apns,
    Fcm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushEnvironment {
    Development,
    Production,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushRegistration {
    #[serde(default)]
    pub service: PushService,
    pub token: String,
    pub environment: PushEnvironment,
    pub grant: String,
    pub key: String,
    #[serde(default)]
    pub withdrawals: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneDiagnostic {
    pub name: String,
    pub device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    pub version: String,
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneRequest {
    View {
        project: Option<String>,
    },
    Answer {
        key: String,
        task: String,
        question: String,
        answer: String,
    },
    Decide {
        key: String,
        card: String,
        update: String,
        answer: String,
    },
    Message {
        key: String,
        target: NavigationTarget,
        text: String,
        photos: Vec<Photo>,
    },
    Steer {
        key: String,
        task: String,
        message: String,
    },
    Stop {
        key: String,
        task: String,
    },
    Continue {
        key: String,
        task: String,
    },
    Push {
        registration: Option<PushRegistration>,
    },
    Diagnostic {
        event: PhoneDiagnostic,
    },
    Leave,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneReply {
    View(Box<PhoneView>),
    Done,
    Accepted { task: String },
    PushKept { kept: bool },
    Refused { code: PhoneRefusal, reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneRefusal {
    Unpaired,
    Request,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneView {
    pub projects: Vec<PhoneProject>,
    pub cards: Vec<CardView>,
    pub tasks: Vec<PhoneTask>,
    pub activity: Vec<TurnView>,
    pub moves: Vec<PhoneMove>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_notes: Vec<PinnedNoteView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneProject {
    pub id: String,
    pub name: String,
    pub target: NavigationTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneTask {
    pub task: String,
    pub project: String,
    pub started: u64,
    pub title: String,
    #[serde(flatten, with = "crate::local::crew_status")]
    pub status: CrewStatus,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneMove {
    pub source: String,
    pub target: String,
    pub step: String,
    pub receiver: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushKind {
    Card,
    Reply,
    Withdraw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithdrawnCard {
    #[serde(rename = "cardId")]
    pub card: String,
    pub pushes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PushPayload {
    Card {
        v: u16,
        kind: PushKind,
        #[serde(rename = "cardId")]
        card: String,
        title: String,
        #[serde(rename = "body")]
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        push: String,
    },
    Withdraw {
        kind: PushKind,
        v: u16,
        cards: Vec<WithdrawnCard>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayPost {
    pub service: PushService,
    pub token: String,
    pub environment: PushEnvironment,
    pub grant: String,
    pub sealed: String,
}
