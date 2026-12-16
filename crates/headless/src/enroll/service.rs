#[cfg(test)]
use std::sync::{Arc, Mutex, PoisonError};
use std::{io, net::SocketAddr, path::Path};

#[cfg(test)]
use orbist_fleet::enrollment::EnrollmentHandoff;
use orbist_fleet::{
    Coordinator,
    enrollment::{
        DEFAULT_ENROLLMENT_TTL_MS, EnrollmentDraft, EnrollmentError, EnrollmentRequest,
        EnrollmentResponse, EnrollmentRetrieval, EnrollmentRetrievalOp, EnrollmentStatus,
        WorkerProfile, generate_request_id,
    },
};
use orbist_net::{Connection, MAX_FRAME_BYTES};
#[cfg(test)]
use orbist_protocol::{
    Advertisement, Message, PairingAccept, ProtocolVersion, Refusal, Transcript,
};
use orbist_protocol::{NodeKey, PeerIdentity, Role, TailnetId, Timestamp};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::{
    identity,
    state::{self, EnrollmentPhase, PendingEnrollment},
};
use crate::{remote, state as device_state};

const MAX_ENROLL_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollErrorCode {
    InvalidRequest,
    InvalidSignature,
    WrongHome,
    WrongIdentity,
    CompareCodeMismatch,
    NotFound,
    Expired,
    Revoked,
    Denied,
    AlreadyConsumed,
    NotApproved,
    AlreadyDecided,
    AlreadyEnrolled,
    DuplicateRequest,
    ReplayDetected,
    CapacityExceeded,
    StaleAuthority,
    StorageUnavailable,
    OfferFailed,
}

impl From<&EnrollmentError> for EnrollErrorCode {
    fn from(error: &EnrollmentError) -> Self {
        orbist_trace::skip!(
            "<EnrollErrorCode as From < & EnrollmentError >>::from only builds an in-memory value and no transition happens"
        );
        match error {
            EnrollmentError::InvalidRequest(_) => Self::InvalidRequest,
            EnrollmentError::InvalidSignature => Self::InvalidSignature,
            EnrollmentError::WrongHome => Self::WrongHome,
            EnrollmentError::WrongIdentity => Self::WrongIdentity,
            EnrollmentError::CompareCodeMismatch => Self::CompareCodeMismatch,
            EnrollmentError::NotFound => Self::NotFound,
            EnrollmentError::Expired => Self::Expired,
            EnrollmentError::Revoked => Self::Revoked,
            EnrollmentError::Denied => Self::Denied,
            EnrollmentError::AlreadyConsumed => Self::AlreadyConsumed,
            EnrollmentError::NotApproved => Self::NotApproved,
            EnrollmentError::AlreadyDecided(_) => Self::AlreadyDecided,
            EnrollmentError::AlreadyEnrolled => Self::AlreadyEnrolled,
            EnrollmentError::DuplicateRequest => Self::DuplicateRequest,
            EnrollmentError::ReplayDetected => Self::ReplayDetected,
            EnrollmentError::CapacityExceeded => Self::CapacityExceeded,
            EnrollmentError::StaleAuthority => Self::StaleAuthority,
            EnrollmentError::StorageUnavailable => Self::StorageUnavailable,
            EnrollmentError::OfferFailed(_) => Self::OfferFailed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EnrollWireRequest {
    Submit(Box<EnrollmentRequest>),
    Retrieve(Box<EnrollmentRetrieval>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum EnrollWireReply {
    Ok(EnrollmentResponse),
    Err {
        code: EnrollErrorCode,
        message: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum EnrollFlowError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Enrollment(#[from] EnrollmentError),
    #[error("device state error: {0}")]
    DeviceState(String),
    #[cfg(test)]
    #[error("pairing refused: {0}")]
    PairingRefused(#[from] Refusal),
    #[cfg(test)]
    #[error("home identity pin mismatch")]
    HomePinMismatch,
    #[cfg(test)]
    #[error("worker identity mismatch")]
    WorkerMismatch,
    #[error("remote service rejected enrollment ({code:?}): {message}")]
    RemoteRejected {
        code: EnrollErrorCode,
        message: String,
    },
    #[error("unexpected reply from enrollment service")]
    UnexpectedReply,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedEnrollment {
    Created {
        state: PendingEnrollment,
        request: Box<EnrollmentRequest>,
    },
    Resumed(PendingEnrollment),
}

#[derive(Debug, Clone)]
pub struct PrepareConfig {
    pub device_name: String,
    pub home_fingerprint: String,
    pub home_addresses: Vec<SocketAddr>,
    pub tailnet_id: String,
    pub requested_role: Role,
    pub requested_profile: WorkerProfile,
    pub ttl_ms: u64,
}

impl PrepareConfig {
    #[must_use]
    pub fn worker_default(
        device_name: String,
        home_fingerprint: String,
        home_addresses: Vec<SocketAddr>,
    ) -> Self {
        orbist_trace::skip!("Builds default enrollment settings only");
        Self {
            device_name,
            home_fingerprint,
            home_addresses,
            tailnet_id: "keyed".to_owned(),
            requested_role: Role::Worker,
            requested_profile: WorkerProfile::standard_worker(),
            ttl_ms: DEFAULT_ENROLLMENT_TTL_MS,
        }
    }
}

pub fn handle_wire_request(
    coordinator: &mut Coordinator,
    request: EnrollWireRequest,
    now: Timestamp,
) -> EnrollWireReply {
    orbist_trace::skip!(
        "Handles an enrollment wire request that carries secrets, so nothing is recorded here"
    );
    let outcome = match request {
        EnrollWireRequest::Submit(request) => coordinator.submit_enrollment(&request, now),
        EnrollWireRequest::Retrieve(retrieval) => coordinator.retrieve_enrollment(&retrieval, now),
    };
    match outcome {
        Ok(response) => EnrollWireReply::Ok(response),
        Err(error) => EnrollWireReply::Err {
            code: EnrollErrorCode::from(&error),
            message: error.to_string(),
        },
    }
}

pub async fn send_enroll_frame<T: Serialize + Sync>(
    connection: &mut impl Connection,
    message: &T,
) -> io::Result<()> {
    orbist_trace::skip!("Raw enrollment frame write carrying secrets, so it is not traced");
    let bytes = serde_json::to_vec(message)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if bytes.len() > MAX_ENROLL_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "enrollment message exceeds maximum size",
        ));
    }
    let mut parts = bytes.chunks(MAX_FRAME_BYTES - 1).peekable();
    while let Some(part) = parts.next() {
        let mut frame = vec![u8::from(parts.peek().is_some())];
        frame.extend_from_slice(part);
        connection.send(frame).await.map_err(io::Error::other)?;
    }
    Ok(())
}

pub async fn recv_enroll_frame<T: DeserializeOwned>(
    connection: &mut impl Connection,
) -> io::Result<T> {
    orbist_trace::skip!("Raw enrollment frame read carrying secrets, so it is not traced");
    let mut bytes = Vec::new();
    loop {
        let frame = connection.receive().await.map_err(io::Error::other)?;
        let (more, part) = frame
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "empty enrollment frame"))?;
        bytes.extend_from_slice(part);
        if bytes.len() > MAX_ENROLL_MESSAGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "enrollment message exceeds maximum size",
            ));
        }
        if *more == 0 {
            return serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
        }
    }
}

#[cfg(test)]
pub async fn serve_enrollment_connection(
    mut connection: impl Connection,
    coordinator: Arc<Mutex<Coordinator>>,
    clock: impl Fn() -> Timestamp + Send + Sync,
) {
    while let Ok(request) = recv_enroll_frame::<EnrollWireRequest>(&mut connection).await {
        let reply = {
            let mut guard = coordinator.lock().unwrap_or_else(PoisonError::into_inner);
            handle_wire_request(&mut guard, request, clock())
        };
        if send_enroll_frame(&mut connection, &reply).await.is_err() {
            return;
        }
    }
}

pub async fn exchange_wire_request(
    connection: &mut impl Connection,
    request: &EnrollWireRequest,
) -> Result<EnrollmentResponse, EnrollFlowError> {
    orbist_trace::skip!(
        "Wire exchange carrying enrollment secrets, so its payloads must not be recorded"
    );
    send_enroll_frame(connection, request).await?;
    match recv_enroll_frame::<EnrollWireReply>(connection).await? {
        EnrollWireReply::Ok(response) => Ok(response),
        EnrollWireReply::Err { code, message } => {
            Err(EnrollFlowError::RemoteRejected { code, message })
        }
    }
}

pub fn prepare_or_resume(
    state_dir: &Path,
    config: &PrepareConfig,
    now: Timestamp,
) -> Result<PreparedEnrollment, EnrollFlowError> {
    orbist_trace::skip!("Chooses between a fresh and a resumed enrollment from stored state");
    std::fs::create_dir_all(state_dir)?;
    let environment_id = identity::device_id(state_dir, || {
        generate_request_id().unwrap_or_else(|_| "env-fallback".to_owned())
    })?;
    let signing_key = device_state::device_key(state_dir)
        .map_err(|error| EnrollFlowError::DeviceState(error.to_string()))?;
    let worker_fingerprint = remote::fingerprint(state_dir)?;

    if let Some(existing) = state::load(state_dir)?
        && existing.home_fingerprint == config.home_fingerprint
        && existing.worker_fingerprint == worker_fingerprint
        && existing.is_resumable(now)
    {
        return Ok(PreparedEnrollment::Resumed(existing));
    }

    let request_id = generate_request_id()?;
    let expires_at = Timestamp(now.0.saturating_add(config.ttl_ms));
    let worker = PeerIdentity {
        node_key: NodeKey(worker_fingerprint.clone()),
        tailnet_id: TailnetId(config.tailnet_id.clone()),
        device_name: config.device_name.clone(),
    };
    let request = EnrollmentRequest::sign(
        &signing_key,
        EnrollmentDraft {
            request_id: request_id.clone(),
            home_fingerprint: config.home_fingerprint.clone(),
            worker,
            requested_role: config.requested_role,
            requested_profile: config.requested_profile.clone(),
            created_at: now,
            expires_at,
        },
    )?;
    let pending = PendingEnrollment {
        request_id,
        environment_id,
        device_name: config.device_name.clone(),
        worker_fingerprint,
        home_fingerprint: config.home_fingerprint.clone(),
        home_addresses: config.home_addresses.clone(),
        requested_role: config.requested_role,
        requested_profile: config.requested_profile.clone(),
        compare_code: request.compare_code(),
        created_at: now,
        expires_at,
        phase: EnrollmentPhase::Pending,
        approved_role: None,
        approved_profile: None,
    };
    state::save(state_dir, &pending)?;
    Ok(PreparedEnrollment::Created {
        state: pending,
        request: Box::new(request),
    })
}

pub fn build_retrieval(
    state_dir: &Path,
    pending: &PendingEnrollment,
    operation: EnrollmentRetrievalOp,
    tailnet_id: &str,
    now: Timestamp,
) -> Result<EnrollmentRetrieval, EnrollFlowError> {
    orbist_trace::skip!("Builds a retrieval request value from enrollment state");
    let signing_key = device_state::device_key(state_dir)
        .map_err(|error| EnrollFlowError::DeviceState(error.to_string()))?;
    let worker = PeerIdentity {
        node_key: NodeKey(pending.worker_fingerprint.clone()),
        tailnet_id: TailnetId(tailnet_id.to_owned()),
        device_name: pending.device_name.clone(),
    };
    Ok(EnrollmentRetrieval::sign(
        &signing_key,
        pending.request_id.clone(),
        pending.home_fingerprint.clone(),
        &worker,
        pending.requested_role,
        operation,
        now,
    )?)
}

pub fn apply_status_update(
    state_dir: &Path,
    pending: &mut PendingEnrollment,
    response: &EnrollmentResponse,
) -> Result<(), EnrollFlowError> {
    orbist_trace::skip!(
        "Applies a status update to in-memory enrollment state; the finish and refuse paths are traced elsewhere"
    );
    if let EnrollmentResponse::Status {
        status,
        approved_role,
        approved_profile,
        ..
    } = response
    {
        pending.phase = match status {
            EnrollmentStatus::Pending => EnrollmentPhase::Pending,
            EnrollmentStatus::Approved => EnrollmentPhase::Approved,
            EnrollmentStatus::Consumed => EnrollmentPhase::Enrolled,
            EnrollmentStatus::Denied => EnrollmentPhase::Denied,
            EnrollmentStatus::Revoked => EnrollmentPhase::Revoked,
            EnrollmentStatus::Expired => EnrollmentPhase::Expired,
        };
        pending.approved_role = *approved_role;
        pending.approved_profile.clone_from(approved_profile);
        state::save(state_dir, pending)?;
        return Ok(());
    }
    Err(EnrollFlowError::UnexpectedReply)
}

#[cfg(test)]
pub fn build_pairing_accept(
    state_dir: &Path,
    pending: &PendingEnrollment,
    handoff: &EnrollmentHandoff,
    challenge_nonce: &[u8; 32],
    tailnet_id: &str,
    capabilities: &[&str],
) -> Result<Message, EnrollFlowError> {
    if handoff.offer.home.identity.node_key.0 != pending.home_fingerprint {
        return Err(EnrollFlowError::HomePinMismatch);
    }
    if handoff.offer.device_name != pending.device_name {
        return Err(EnrollFlowError::WorkerMismatch);
    }
    let signing_key = device_state::device_key(state_dir)
        .map_err(|error| EnrollFlowError::DeviceState(error.to_string()))?;
    let worker = PeerIdentity {
        node_key: NodeKey(pending.worker_fingerprint.clone()),
        tailnet_id: TailnetId(tailnet_id.to_owned()),
        device_name: pending.device_name.clone(),
    };
    let proof = signing_key
        .prove(&Transcript {
            nonce: challenge_nonce,
            identity: &worker,
            role: handoff.role,
        })
        .map_err(|error| EnrollFlowError::DeviceState(error.to_string()))?;
    Ok(Message::PairingAccept(PairingAccept {
        offer_id: handoff.offer.offer_id,
        secret: handoff.offer.secret,
        role: handoff.role,
        advertisement: Advertisement::new(ProtocolVersion::CURRENT, capabilities),
        proof,
    }))
}

#[cfg(test)]
pub fn complete_pinned_pairing(
    state_dir: &Path,
    pending: &mut PendingEnrollment,
    handoff: &EnrollmentHandoff,
    tailnet_id: &str,
    capabilities: &[&str],
    coordinator: &mut Coordinator,
    now: Timestamp,
) -> Result<Message, EnrollFlowError> {
    let worker = PeerIdentity {
        node_key: NodeKey(pending.worker_fingerprint.clone()),
        tailnet_id: TailnetId(tailnet_id.to_owned()),
        device_name: pending.device_name.clone(),
    };
    let mut session = coordinator
        .open(worker)
        .map_err(|_| EnrollFlowError::PairingRefused(Refusal::ForeignTailnet))?;
    let Message::Challenge { nonce } = session.challenge() else {
        return Err(EnrollFlowError::UnexpectedReply);
    };
    let accept = build_pairing_accept(
        state_dir,
        pending,
        handoff,
        &nonce,
        tailnet_id,
        capabilities,
    )?;
    let welcome = coordinator.receive(&mut session, accept, now)?;
    if matches!(welcome, Message::Welcome { .. }) {
        pending.phase = EnrollmentPhase::Enrolled;
        pending.approved_role = Some(handoff.role);
        pending.approved_profile = Some(handoff.profile.clone());
        state::save(state_dir, pending)?;
        Ok(welcome)
    } else {
        Err(EnrollFlowError::UnexpectedReply)
    }
}
