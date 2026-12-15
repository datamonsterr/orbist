use std::ops::RangeInclusive;

use orbist_domain::projects::NavigationTarget;
use serde::{Deserialize, Serialize};

use crate::{CardView, CrewStatus, TurnView};

pub const PHONE_VERSION: u16 = 1;
pub const PHONE_WINDOW: RangeInclusive<u16> = 1..=PHONE_VERSION;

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
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum PhoneRequest {
    Join {
        version: u16,
        code: String,
        name: String,
        system: PhoneSystem,
    },
    Hello {
        version: u16,
    },
    View {
        project: Option<String>,
    },
    Watch {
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
    Leave,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum PhoneReply {
    Welcome { version: u16, computer: String },
    View(Box<PhoneView>),
    Done,
    Accepted { task: String },
    PushKept { kept: bool },
    Refused { code: PhoneRefusal, reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneRefusal {
    Update,
    Unpaired,
    Invite,
    Request,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneView {
    pub projects: Vec<PhoneProject>,
    pub cards: Vec<CardView>,
    pub tasks: Vec<PhoneTask>,
    pub activity: Vec<TurnView>,
    pub moves: Vec<PhoneMove>,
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
    pub title: String,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithdrawnCard {
    pub card: String,
    pub pushes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum PushPayload {
    Card {
        v: u16,
        kind: PushKind,
        card: String,
        title: String,
        text: String,
        push: String,
    },
    Withdraw {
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
