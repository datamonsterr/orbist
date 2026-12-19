use serde::{Deserialize, Serialize};

fn skew_guidance(offered: u16, floor: u16, ceiling: u16) -> &'static str {
    orbist_trace::skip!("Pure guidance text for version skew errors");
    if offered < floor {
        "update the remote peer"
    } else if offered > ceiling {
        "update Orbist on this computer"
    } else {
        "align both sides to a matching version"
    }
}

#[must_use]
pub fn version_skew_detail(
    offered: u16,
    floor: u16,
    ceiling: u16,
    peer_role: Option<crate::Role>,
) -> String {
    orbist_trace::skip!("Pure formatting of version skew refusal details");
    let supported = if floor == ceiling {
        floor.to_string()
    } else {
        format!("{floor}..={ceiling}")
    };
    let (subject, side) = match peer_role {
        Some(crate::Role::Worker) => ("worker", "worker"),
        Some(crate::Role::Phone) => ("phone", "phone"),
        Some(crate::Role::Standby) => ("standby", "standby"),
        Some(crate::Role::Witness) => ("witness", "witness"),
        Some(crate::Role::Coordinator) => ("coordinator", "coordinator"),
        None => ("peer", "peer"),
    };
    if offered < floor {
        format!(
            "{subject} protocol major {offered} is incompatible with coordinator supported {supported}; update the {side}"
        )
    } else if offered > ceiling {
        format!(
            "{subject} protocol major {offered} is incompatible with coordinator supported {supported}; update the coordinator"
        )
    } else {
        format!(
            "{subject} protocol major {offered} is incompatible with coordinator supported {supported}; align both sides to a matching version"
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error(
        "protocol major {offered} is incompatible with supported {floor}..={ceiling}; {}",
        skew_guidance(*offered, *floor, *ceiling)
    )]
    MajorOutOfWindow {
        offered: u16,
        floor: u16,
        ceiling: u16,
    },
    #[error("malformed wire data: {0}")]
    Malformed(String),
    #[error("system randomness is unavailable: {0}")]
    Entropy(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    #[error("protocol major is outside the supported window")]
    MajorOutOfWindow,
    #[error("device belongs to another tailnet")]
    ForeignTailnet,
    #[error("pairing credential is unknown")]
    UnknownCredential,
    #[error("pairing credential was already used")]
    CredentialReused,
    #[error("pairing credential expired")]
    CredentialExpired,
    #[error("request is outside the granted device or role")]
    OutOfScope,
    #[error("device is already enrolled")]
    DuplicateEnrollment,
    #[error(
        "the coordinator refused this computer (not pinned or trusted); on the coordinator, allow its key with --pin NAME=FINGERPRINT, printed here by `orbist --headless remote-key --state DIR`"
    )]
    NotEnrolled,
    #[error("device was revoked")]
    Revoked,
    #[error("identity proof does not match the pinned device")]
    InvalidProof,
    #[error("message needs an authenticated session")]
    Unauthenticated,
    #[error("attempt is already assigned to another device")]
    AttemptAlreadyAssigned,
    #[error("the home could not record the change")]
    StorageUnavailable,
    #[error("the home holds an older authority generation")]
    StaleGeneration,
}
