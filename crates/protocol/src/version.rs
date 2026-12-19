use std::{collections::BTreeSet, ops::RangeInclusive};

use serde::{Deserialize, Serialize};

use crate::ProtocolError;

pub const HOME_MAJOR: u16 = 16;
pub const VIEW_FLOOR: u16 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

impl ProtocolVersion {
    pub const CURRENT: Self = Self {
        major: HOME_MAJOR,
        minor: 0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Coordinator,
    Standby,
    Witness,
    Worker,
    Phone,
}

impl Role {
    #[must_use]
    pub fn access(self) -> Access {
        match self {
            Self::Phone => Access::View,
            Self::Coordinator | Self::Standby | Self::Witness | Self::Worker => Access::Work,
        }
    }

    #[must_use]
    pub fn runs_work(self) -> bool {
        matches!(self, Self::Coordinator | Self::Standby | Self::Worker)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Work,
    View,
}

impl Access {
    #[must_use]
    pub fn window(self) -> RangeInclusive<u16> {
        match self {
            Self::Work => HOME_MAJOR..=HOME_MAJOR,
            Self::View => VIEW_FLOOR..=HOME_MAJOR,
        }
    }

    pub fn admit(self, major: u16) -> Result<(), ProtocolError> {
        orbist_trace::skip!("Pure protocol major version window check");
        let window = self.window();
        if window.contains(&major) {
            Ok(())
        } else {
            Err(ProtocolError::MajorOutOfWindow {
                offered: major,
                floor: *window.start(),
                ceiling: *window.end(),
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advertisement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<std::net::SocketAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    pub version: ProtocolVersion,
    pub capabilities: BTreeSet<String>,
}

impl Advertisement {
    #[must_use]
    pub fn new(version: ProtocolVersion, capabilities: &[&str]) -> Self {
        orbist_trace::skip!("Creates an unbound protocol advertisement");
        Self {
            address: None,
            route: None,
            version,
            capabilities: capabilities.iter().map(ToString::to_string).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiated {
    pub version: ProtocolVersion,
    pub capabilities: BTreeSet<String>,
}

impl Negotiated {
    #[must_use]
    pub fn allows(&self, capability: &str) -> bool {
        self.capabilities.contains(capability)
    }

    #[must_use]
    pub fn summary(&self, local: ProtocolVersion, remote_role: Role) -> String {
        orbist_trace::skip!("Pure summary formatting for negotiated protocol versions");
        let kind = match remote_role.access() {
            Access::View => "view",
            Access::Work => "worker",
        };
        format!(
            "accepted {kind} on protocol v{}.{} with home v{}.{}",
            self.version.major, self.version.minor, local.major, local.minor
        )
    }
}

pub fn negotiate(
    local: &Advertisement,
    remote: &Advertisement,
    remote_role: Role,
) -> Result<Negotiated, ProtocolError> {
    remote_role.access().admit(remote.version.major)?;
    Ok(Negotiated {
        version: local.version.min(remote.version),
        capabilities: local
            .capabilities
            .intersection(&remote.capabilities)
            .cloned()
            .collect(),
    })
}
