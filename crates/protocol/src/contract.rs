mod channels;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Access, Advertisement, HOME_MAJOR, ProtocolVersion};
pub use channels::{classify, known_push};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Id {
    Number(u64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Frame {
    Invoke {
        id: Id,
        channel: String,
        args: Vec<Value>,
    },
    Push {
        seq: u64,
        channel: String,
        payload: Value,
    },
    Result {
        id: Id,
        #[serde(flatten)]
        response: Response,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Response {
    Success {
        ok: Flag<true>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
    },
    Failure {
        ok: Flag<false>,
        error: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flag<const EXPECTED: bool>;

impl<const EXPECTED: bool> Serialize for Flag<EXPECTED> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(EXPECTED)
    }
}

impl<'de, const EXPECTED: bool> Deserialize<'de> for Flag<EXPECTED> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if bool::deserialize(deserializer)? == EXPECTED {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom("unexpected result flag"))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSessions {
    pub stopped: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Read,
    Change,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Views,
    Work,
    Home,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Denial {
    #[error("unknown request")]
    Unknown,
    #[error("request effect or reach mismatch")]
    Scope,
    #[error("update the peer to make changes")]
    Peer,
    #[error("update the home to make changes")]
    Home,
}

pub fn authorize(
    peer: ProtocolVersion,
    origin: Reach,
    effect: Effect,
    channel: &str,
    args: &[Value],
) -> Result<Effect, Denial> {
    if classify(channel).ok_or(Denial::Unknown)? != (effect, origin) {
        return Err(Denial::Scope);
    }
    let access = match origin {
        Reach::Views => Access::View,
        Reach::Home | Reach::Work => Access::Work,
    };
    if effect == Effect::Read
        || access.window().contains(&peer.major)
        || (origin == Reach::Views && split_exception(channel, args))
    {
        return Ok(effect);
    }
    Err(if peer.major < HOME_MAJOR {
        Denial::Peer
    } else {
        Denial::Home
    })
}

fn split_exception(channel: &str, args: &[Value]) -> bool {
    match (channel, args) {
        ("inf:converse", [Value::String(text)]) => {
            !text.trim().is_empty() && text.encode_utf16().count() <= 20_000
        }
        ("inf:home-update:install" | "inf:home-update:later", []) => true,
        ("inf:home-update:install", [Value::Object(options)]) => {
            options.iter().all(|(key, value)| {
                matches!(key.as_str(), "now" | "allowPasswordFree") && value == true
            })
        }
        _ => false,
    }
}

pub struct HomeFeatures {
    home: Advertisement,
    changes: std::collections::BTreeSet<String>,
}

impl HomeFeatures {
    #[must_use]
    pub fn new(major: u16, capabilities: &[&str], changes: &[&str]) -> Self {
        Self {
            home: Advertisement::new(ProtocolVersion { major, minor: 0 }, capabilities),
            changes: changes.iter().map(ToString::to_string).collect(),
        }
    }

    #[must_use]
    pub fn can_update(&self) -> bool {
        self.home.capabilities.contains("connection")
            && (self.home.version.major >= 17 || self.changes.contains("home-update"))
    }

    #[must_use]
    pub fn hears_while_reading(&self, view_major: u16) -> bool {
        self.home.version.major >= 16
            || self.home.version.major > view_major
            || self.changes.contains("messages-while-reading")
    }
}
