use std::collections::{BTreeMap, BTreeSet};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_protocol::{
    DeviceKey, IdentityProof, PairingOffer, PeerIdentity, Refusal, Role, Timestamp, Transcript,
    fleet::Participation, nonce,
};
use orbist_store::{Change, Record, Scope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::Coordinator;

pub const ENROLLMENT_PREFIX: &str = "enroll/request/";
pub const DEFAULT_ENROLLMENT_TTL_MS: u64 = 24 * 60 * 60 * 1_000;
pub const MAX_ENROLLMENT_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
pub const HANDOFF_TTL_MS: u64 = 15 * 60 * 1_000;
pub const MAX_PENDING_ENROLLMENTS: usize = 64;
const MAX_SEEN_NONCES: usize = 32;
const MAX_ID_LEN: usize = 128;
const MAX_NAME_LEN: usize = 128;
const SUBMIT_DOMAIN: &str = "orbist-unattended-enroll-submit-v1";
const RETRIEVE_DOMAIN: &str = "orbist-unattended-enroll-retrieve-v1";
const COMPARE_DOMAIN: &str = "orbist-unattended-enroll-compare-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerProfile {
    pub name: String,
    pub participation: Participation,
    #[serde(default)]
    pub capabilities: BTreeSet<String>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

impl WorkerProfile {
    #[must_use]
    pub fn standard_worker() -> Self {
        orbist_trace::skip!("Pure worker profile constructor");
        Self {
            name: "standard-worker".to_owned(),
            participation: Participation::Automatic,
            capabilities: BTreeSet::new(),
            labels: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn explicit_only_worker() -> Self {
        orbist_trace::skip!("Pure worker profile constructor");
        Self {
            name: "explicit-only-worker".to_owned(),
            participation: Participation::ExplicitOnly,
            capabilities: BTreeSet::new(),
            labels: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn paused_worker() -> Self {
        orbist_trace::skip!("Pure worker profile constructor");
        Self {
            name: "paused-worker".to_owned(),
            participation: Participation::Paused,
            capabilities: BTreeSet::new(),
            labels: BTreeMap::new(),
        }
    }

    fn validate(&self) -> Result<(), EnrollmentError> {
        orbist_trace::skip!("Pure profile name validation");
        let trimmed = self.name.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_NAME_LEN {
            return Err(EnrollmentError::InvalidRequest("invalid profile name"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentStatus {
    Pending,
    Approved,
    Consumed,
    Denied,
    Revoked,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentRetrievalOp {
    Status,
    Claim,
}

impl EnrollmentRetrievalOp {
    const fn tag(self) -> &'static str {
        orbist_trace::skip!("Pure operation tag mapping");
        match self {
            Self::Status => "status",
            Self::Claim => "claim",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentRequest {
    pub request_id: String,
    pub home_fingerprint: String,
    pub worker: PeerIdentity,
    pub requested_role: Role,
    pub requested_profile: WorkerProfile,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub request_nonce: [u8; 32],
    pub proof: IdentityProof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollmentDraft {
    pub request_id: String,
    pub home_fingerprint: String,
    pub worker: PeerIdentity,
    pub requested_role: Role,
    pub requested_profile: WorkerProfile,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

impl EnrollmentRequest {
    pub fn sign(key: &DeviceKey, draft: EnrollmentDraft) -> Result<Self, EnrollmentError> {
        orbist_trace::skip!(
            "Signs an enrollment request with the device key; key material and proofs are not traced"
        );
        let request_nonce = nonce().map_err(|_| EnrollmentError::InvalidRequest("entropy"))?;
        let digest = submission_digest(&draft, &request_nonce)?;
        let proof = key
            .prove(&Transcript {
                nonce: &digest,
                identity: &draft.worker,
                role: draft.requested_role,
            })
            .map_err(|_| EnrollmentError::InvalidSignature)?;
        Ok(Self {
            request_id: draft.request_id,
            home_fingerprint: draft.home_fingerprint,
            worker: draft.worker,
            requested_role: draft.requested_role,
            requested_profile: draft.requested_profile,
            created_at: draft.created_at,
            expires_at: draft.expires_at,
            request_nonce,
            proof,
        })
    }

    pub fn verify(&self) -> Result<(), EnrollmentError> {
        orbist_trace::skip!("Verifies an enrollment proof; proof material is not traced");
        let draft = EnrollmentDraft {
            request_id: self.request_id.clone(),
            home_fingerprint: self.home_fingerprint.clone(),
            worker: self.worker.clone(),
            requested_role: self.requested_role,
            requested_profile: self.requested_profile.clone(),
            created_at: self.created_at,
            expires_at: self.expires_at,
        };
        let digest = submission_digest(&draft, &self.request_nonce)?;
        let transcript = Transcript {
            nonce: &digest,
            identity: &self.worker,
            role: self.requested_role,
        };
        if self.proof.verifies(&transcript) {
            Ok(())
        } else {
            Err(EnrollmentError::InvalidSignature)
        }
    }

    #[must_use]
    pub fn compare_code(&self) -> String {
        orbist_trace::skip!("Pure comparison code derivation");
        compare_code(
            &self.request_id,
            &self.home_fingerprint,
            &self.worker,
            &self.proof.device_key,
            self.requested_role,
            self.expires_at,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentRetrieval {
    pub request_id: String,
    pub home_fingerprint: String,
    pub operation: EnrollmentRetrievalOp,
    pub retrieval_nonce: [u8; 32],
    pub requested_at: Timestamp,
    pub proof: IdentityProof,
}

impl EnrollmentRetrieval {
    pub fn sign(
        key: &DeviceKey,
        request_id: String,
        home_fingerprint: String,
        worker: &PeerIdentity,
        requested_role: Role,
        operation: EnrollmentRetrievalOp,
        requested_at: Timestamp,
    ) -> Result<Self, EnrollmentError> {
        orbist_trace::skip!(
            "Signs a retrieval request with the device key; key material and proofs are not traced"
        );
        let retrieval_nonce = nonce().map_err(|_| EnrollmentError::InvalidRequest("entropy"))?;
        let digest = retrieval_digest(
            &request_id,
            &home_fingerprint,
            operation,
            &retrieval_nonce,
            requested_at,
        )?;
        let proof = key
            .prove(&Transcript {
                nonce: &digest,
                identity: worker,
                role: requested_role,
            })
            .map_err(|_| EnrollmentError::InvalidSignature)?;
        Ok(Self {
            request_id,
            home_fingerprint,
            operation,
            retrieval_nonce,
            requested_at,
            proof,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentApproval {
    pub request_id: String,
    pub worker_fingerprint: String,
    pub compare_code: String,
    pub role: Role,
    pub profile: WorkerProfile,
    pub approver_device: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentHandoff {
    pub request_id: String,
    pub role: Role,
    pub profile: WorkerProfile,
    pub offer: PairingOffer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentSummary {
    pub request_id: String,
    pub device_name: String,
    pub worker_fingerprint: String,
    pub compare_code: String,
    pub requested_role: Role,
    pub requested_profile: WorkerProfile,
    pub approved_role: Option<Role>,
    pub approved_profile: Option<WorkerProfile>,
    pub status: EnrollmentStatus,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub decided_at: Option<Timestamp>,
    pub consumed_at: Option<Timestamp>,
    pub approver_device: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EnrollmentResponse {
    Submitted {
        request_id: String,
        compare_code: String,
        status: EnrollmentStatus,
        expires_at: Timestamp,
    },
    Status {
        request_id: String,
        status: EnrollmentStatus,
        approved_role: Option<Role>,
        approved_profile: Option<WorkerProfile>,
        expires_at: Timestamp,
    },
    Handoff(Box<EnrollmentHandoff>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct EnrollmentRecord {
    request_id: String,
    home_fingerprint: String,
    worker: PeerIdentity,
    device_key: [u8; 32],
    requested_role: Role,
    requested_profile: WorkerProfile,
    approved_role: Option<Role>,
    approved_profile: Option<WorkerProfile>,
    approver_device: Option<String>,
    compare_code: String,
    created_at: Timestamp,
    expires_at: Timestamp,
    decided_at: Option<Timestamp>,
    consumed_at: Option<Timestamp>,
    status: EnrollmentStatus,
    offer_id: Option<[u8; 32]>,
    pending_handoff: Option<EnrollmentHandoff>,
    #[serde(default)]
    seen_nonces: Vec<[u8; 32]>,
}

impl EnrollmentRecord {
    fn effective_status(&self, now: Timestamp) -> EnrollmentStatus {
        orbist_trace::skip!("Pure enrollment status derivation from the expiry");
        match self.status {
            EnrollmentStatus::Pending | EnrollmentStatus::Approved if now >= self.expires_at => {
                EnrollmentStatus::Expired
            }
            other => other,
        }
    }

    fn summary(&self, now: Timestamp) -> EnrollmentSummary {
        orbist_trace::skip!("Pure enrollment summary projection");
        EnrollmentSummary {
            request_id: self.request_id.clone(),
            device_name: self.worker.device_name.clone(),
            worker_fingerprint: self.worker.node_key.0.clone(),
            compare_code: self.compare_code.clone(),
            requested_role: self.requested_role,
            requested_profile: self.requested_profile.clone(),
            approved_role: self.approved_role,
            approved_profile: self.approved_profile.clone(),
            status: self.effective_status(now),
            created_at: self.created_at,
            expires_at: self.expires_at,
            decided_at: self.decided_at,
            consumed_at: self.consumed_at,
            approver_device: self.approver_device.clone(),
        }
    }

    fn record_nonce(&mut self, seen: [u8; 32]) {
        orbist_trace::skip!("Replay nonce bookkeeping; nonces are not traced");
        if self.seen_nonces.len() >= MAX_SEEN_NONCES {
            self.seen_nonces.remove(0);
        }
        self.seen_nonces.push(seen);
    }

    fn change(&self, now: Timestamp) -> Result<Change, EnrollmentError> {
        orbist_trace::skip!(
            "Pure change builder; the enrollment transitions record what they save"
        );
        Ok(Change::Put(Record {
            scope: Scope::Engine,
            key: record_key(&self.request_id),
            updated_at: now.0,
            value: serde_json::to_value(self).map_err(|_| EnrollmentError::StorageUnavailable)?,
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnrollmentError {
    #[error("invalid enrollment request: {0}")]
    InvalidRequest(&'static str),
    #[error("enrollment signature verification failed")]
    InvalidSignature,
    #[error("enrollment request targets a different home")]
    WrongHome,
    #[error("enrollment identity does not match the pinned device key")]
    WrongIdentity,
    #[error("compare code does not match the pending request")]
    CompareCodeMismatch,
    #[error("enrollment request was not found")]
    NotFound,
    #[error("enrollment request expired")]
    Expired,
    #[error("enrollment request or device was revoked")]
    Revoked,
    #[error("enrollment request was denied")]
    Denied,
    #[error("enrollment handoff was already consumed")]
    AlreadyConsumed,
    #[error("enrollment request has not been approved yet")]
    NotApproved,
    #[error("enrollment request was already decided")]
    AlreadyDecided(EnrollmentStatus),
    #[error("device is already enrolled")]
    AlreadyEnrolled,
    #[error("enrollment request id already exists")]
    DuplicateRequest,
    #[error("replayed enrollment retrieval nonce")]
    ReplayDetected,
    #[error("too many pending enrollment requests")]
    CapacityExceeded,
    #[error("coordinator does not hold current authority")]
    StaleAuthority,
    #[error("durable coordinator storage is unavailable")]
    StorageUnavailable,
    #[error("could not issue pinned pairing offer: {0}")]
    OfferFailed(String),
}

fn record_key(request_id: &str) -> String {
    orbist_trace::skip!("Pure journal key formatter for enrollment records");
    format!("{ENROLLMENT_PREFIX}{request_id}")
}

fn valid_id(id: &str) -> bool {
    orbist_trace::skip!("Pure identifier validation");
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_fingerprint(fingerprint: &str) -> bool {
    orbist_trace::skip!("Pure fingerprint validation");
    !fingerprint.trim().is_empty() && fingerprint.len() <= MAX_ID_LEN
}

fn valid_device_name(name: &str) -> bool {
    orbist_trace::skip!("Pure device name validation");
    let trimmed = name.trim();
    !trimmed.is_empty() && trimmed.len() <= MAX_NAME_LEN
}

fn ct_str_eq(left: &str, right: &str) -> bool {
    orbist_trace::skip!("Constant time comparison of secret strings; nothing is traced");
    left.len() == right.len() && bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

#[must_use]
pub fn normalize_compare_code(code: &str) -> String {
    orbist_trace::skip!("Pure comparison code normalisation");
    let hex: String = code
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-')
        .map(|ch| ch.to_ascii_uppercase())
        .collect();
    if hex.len() == 12 {
        format!("{}-{}-{}", &hex[0..4], &hex[4..8], &hex[8..12])
    } else {
        hex
    }
}

#[must_use]
pub fn compare_code(
    request_id: &str,
    home_fingerprint: &str,
    worker: &PeerIdentity,
    device_key: &[u8; 32],
    role: Role,
    expires_at: Timestamp,
) -> String {
    orbist_trace::skip!("Pure comparison code derivation from public keys");
    let mut hasher = Sha256::new();
    hasher.update(COMPARE_DOMAIN.as_bytes());
    hasher.update([0]);
    hasher.update(request_id.as_bytes());
    hasher.update([0]);
    hasher.update(home_fingerprint.as_bytes());
    hasher.update([0]);
    hasher.update(worker.node_key.0.as_bytes());
    hasher.update([0]);
    hasher.update(worker.tailnet_id.0.as_bytes());
    hasher.update([0]);
    hasher.update(worker.device_name.as_bytes());
    hasher.update([0]);
    hasher.update(device_key);
    hasher.update([0]);
    hasher.update(role_tag(role).as_bytes());
    hasher.update(expires_at.0.to_be_bytes());
    let digest = hasher.finalize();
    format!(
        "{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}",
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5]
    )
}

const fn role_tag(role: Role) -> &'static str {
    orbist_trace::skip!("Pure role tag mapping");
    match role {
        Role::Coordinator => "coordinator",
        Role::Standby => "standby",
        Role::Witness => "witness",
        Role::Worker => "worker",
        Role::Phone => "phone",
    }
}

pub fn generate_request_id() -> Result<String, EnrollmentError> {
    orbist_trace::skip!("Generates a random request id; entropy is not traced");
    let bytes = nonce().map_err(|_| EnrollmentError::InvalidRequest("entropy"))?;
    Ok(URL_SAFE_NO_PAD.encode(&bytes[..16]))
}

pub fn submission_digest(
    draft: &EnrollmentDraft,
    request_nonce: &[u8; 32],
) -> Result<[u8; 32], EnrollmentError> {
    orbist_trace::skip!("Pure digest of a signed submission");
    let payload = serde_json::to_vec(&(
        SUBMIT_DOMAIN,
        &draft.request_id,
        &draft.home_fingerprint,
        &draft.worker,
        draft.requested_role,
        &draft.requested_profile,
        draft.created_at,
        draft.expires_at,
        request_nonce,
    ))
    .map_err(|_| EnrollmentError::InvalidRequest("malformed payload"))?;
    Ok(Sha256::digest(payload).into())
}

pub fn retrieval_digest(
    request_id: &str,
    home_fingerprint: &str,
    operation: EnrollmentRetrievalOp,
    retrieval_nonce: &[u8; 32],
    requested_at: Timestamp,
) -> Result<[u8; 32], EnrollmentError> {
    orbist_trace::skip!("Pure digest of a signed retrieval");
    let payload = serde_json::to_vec(&(
        RETRIEVE_DOMAIN,
        request_id,
        home_fingerprint,
        operation.tag(),
        retrieval_nonce,
        requested_at,
    ))
    .map_err(|_| EnrollmentError::InvalidRequest("malformed payload"))?;
    Ok(Sha256::digest(payload).into())
}

impl Coordinator {
    fn require_enrollment_authority(&self) -> Result<(), EnrollmentError> {
        orbist_trace::skip!("Read-only authority check; callers record the refusal");
        if self.store.is_none() {
            return Err(EnrollmentError::StorageUnavailable);
        }
        self.generation()
            .map(|_| ())
            .map_err(|_| EnrollmentError::StaleAuthority)
    }

    fn load_enrollment_records(&self) -> Result<Vec<EnrollmentRecord>, EnrollmentError> {
        orbist_trace::skip!("Read-only enrollment record loading");
        let records = self
            .records(Scope::Engine)
            .map_err(|_| EnrollmentError::StorageUnavailable)?;
        let mut out = Vec::new();
        for record in records {
            if record.key.starts_with(ENROLLMENT_PREFIX) {
                let parsed: EnrollmentRecord = serde_json::from_value(record.value)
                    .map_err(|_| EnrollmentError::StorageUnavailable)?;
                out.push(parsed);
            }
        }
        Ok(out)
    }

    fn load_enrollment(
        &self,
        request_id: &str,
    ) -> Result<Option<EnrollmentRecord>, EnrollmentError> {
        orbist_trace::skip!("Read-only enrollment record lookup");
        let key = record_key(request_id);
        let records = self
            .records(Scope::Engine)
            .map_err(|_| EnrollmentError::StorageUnavailable)?;
        for record in records {
            if record.key == key {
                let parsed: EnrollmentRecord = serde_json::from_value(record.value)
                    .map_err(|_| EnrollmentError::StorageUnavailable)?;
                return Ok(Some(parsed));
            }
        }
        Ok(None)
    }

    pub fn submit_enrollment(
        &mut self,
        request: &EnrollmentRequest,
        now: Timestamp,
    ) -> Result<EnrollmentResponse, EnrollmentError> {
        orbist_trace::event!("enrollment.submitted", "request": request.request_id);
        self.require_enrollment_authority()?;
        if !valid_id(&request.request_id) {
            return Err(EnrollmentError::InvalidRequest("invalid request id"));
        }
        if !valid_device_name(&request.worker.device_name) {
            return Err(EnrollmentError::InvalidRequest("invalid device name"));
        }
        if !valid_fingerprint(&request.worker.node_key.0) {
            return Err(EnrollmentError::InvalidRequest(
                "invalid worker fingerprint",
            ));
        }
        request.requested_profile.validate()?;
        if request.expires_at <= now || request.expires_at <= request.created_at {
            return Err(EnrollmentError::Expired);
        }
        let lifetime = request.expires_at.0.saturating_sub(now.0);
        if lifetime > MAX_ENROLLMENT_TTL_MS {
            return Err(EnrollmentError::InvalidRequest("expiry exceeds limit"));
        }
        if !ct_str_eq(&request.home_fingerprint, &self.identity.node_key.0)
            || request.worker.tailnet_id != self.identity.tailnet_id
        {
            return Err(EnrollmentError::WrongHome);
        }
        if let Some(member) = self.members.get(&request.worker.node_key) {
            if member.revoked {
                return Err(EnrollmentError::Revoked);
            }
            return Err(EnrollmentError::AlreadyEnrolled);
        }
        request.verify()?;
        let existing = self.load_enrollment_records()?;
        if existing
            .iter()
            .any(|record| record.request_id == request.request_id)
        {
            return Err(EnrollmentError::DuplicateRequest);
        }
        let active_pending = existing
            .iter()
            .filter(|record| record.effective_status(now) == EnrollmentStatus::Pending)
            .count();
        if active_pending >= MAX_PENDING_ENROLLMENTS {
            return Err(EnrollmentError::CapacityExceeded);
        }
        let code = request.compare_code();
        let record = EnrollmentRecord {
            request_id: request.request_id.clone(),
            home_fingerprint: request.home_fingerprint.clone(),
            worker: request.worker.clone(),
            device_key: request.proof.device_key,
            requested_role: request.requested_role,
            requested_profile: request.requested_profile.clone(),
            approved_role: None,
            approved_profile: None,
            approver_device: None,
            compare_code: code.clone(),
            created_at: request.created_at,
            expires_at: request.expires_at,
            decided_at: None,
            consumed_at: None,
            status: EnrollmentStatus::Pending,
            offer_id: None,
            pending_handoff: None,
            seen_nonces: Vec::new(),
        };
        self.commit(&[record.change(now)?])
            .map_err(|_| EnrollmentError::StorageUnavailable)?;
        Ok(EnrollmentResponse::Submitted {
            request_id: record.request_id,
            compare_code: code,
            status: EnrollmentStatus::Pending,
            expires_at: record.expires_at,
        })
    }

    pub fn list_enrollments(
        &self,
        now: Timestamp,
    ) -> Result<Vec<EnrollmentSummary>, EnrollmentError> {
        orbist_trace::skip!("Read-only enrollment listing");
        let mut summaries: Vec<EnrollmentSummary> = self
            .load_enrollment_records()?
            .into_iter()
            .map(|record| record.summary(now))
            .collect();
        summaries.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.request_id.cmp(&right.request_id))
        });
        Ok(summaries)
    }

    pub fn enrollment_summary(
        &self,
        request_id: &str,
        now: Timestamp,
    ) -> Result<Option<EnrollmentSummary>, EnrollmentError> {
        orbist_trace::skip!("Read-only enrollment summary lookup");
        Ok(self
            .load_enrollment(request_id)?
            .map(|record| record.summary(now)))
    }

    pub fn approve_enrollment(
        &mut self,
        approval: &EnrollmentApproval,
        now: Timestamp,
    ) -> Result<EnrollmentSummary, EnrollmentError> {
        orbist_trace::event!("enrollment.approved", "request": approval.request_id);
        self.require_enrollment_authority()?;
        approval.profile.validate()?;
        if approval.approver_device.trim().is_empty() {
            return Err(EnrollmentError::InvalidRequest("missing approver device"));
        }
        let mut record = self
            .load_enrollment(&approval.request_id)?
            .ok_or(EnrollmentError::NotFound)?;
        match record.status {
            EnrollmentStatus::Pending => {}
            EnrollmentStatus::Revoked => return Err(EnrollmentError::Revoked),
            EnrollmentStatus::Denied => return Err(EnrollmentError::Denied),
            EnrollmentStatus::Consumed => return Err(EnrollmentError::AlreadyConsumed),
            other => return Err(EnrollmentError::AlreadyDecided(other)),
        }
        if now >= record.expires_at {
            return Err(EnrollmentError::Expired);
        }
        if !ct_str_eq(&approval.worker_fingerprint, &record.worker.node_key.0) {
            return Err(EnrollmentError::WrongIdentity);
        }
        let normalized = normalize_compare_code(&approval.compare_code);
        if !ct_str_eq(&normalized, &record.compare_code) {
            return Err(EnrollmentError::CompareCodeMismatch);
        }
        if let Some(member) = self.members.get(&record.worker.node_key) {
            if member.revoked {
                return Err(EnrollmentError::Revoked);
            }
            return Err(EnrollmentError::AlreadyEnrolled);
        }
        let offer_expiry = Timestamp(
            now.0
                .saturating_add(HANDOFF_TTL_MS)
                .min(record.expires_at.0),
        );
        let offer = self
            .issue_offer_to(
                &record.worker.device_name,
                approval.role,
                offer_expiry,
                Some(record.worker.node_key.clone()),
            )
            .map_err(|error| EnrollmentError::OfferFailed(error.to_string()))?;
        record.status = EnrollmentStatus::Approved;
        record.approved_role = Some(approval.role);
        record.approved_profile = Some(approval.profile.clone());
        record.approver_device = Some(approval.approver_device.clone());
        record.decided_at = Some(now);
        record.offer_id = Some(offer.offer_id);
        record.pending_handoff = Some(EnrollmentHandoff {
            request_id: record.request_id.clone(),
            role: approval.role,
            profile: approval.profile.clone(),
            offer,
        });
        self.commit(&[record.change(now)?])
            .map_err(|_| EnrollmentError::StorageUnavailable)?;
        Ok(record.summary(now))
    }

    pub fn deny_enrollment(
        &mut self,
        request_id: &str,
        now: Timestamp,
    ) -> Result<EnrollmentSummary, EnrollmentError> {
        orbist_trace::skip!("Delegates to transition_terminal, which records the denial");
        self.transition_terminal(request_id, EnrollmentStatus::Denied, now)
    }

    pub fn revoke_enrollment(
        &mut self,
        request_id: &str,
        now: Timestamp,
    ) -> Result<EnrollmentSummary, EnrollmentError> {
        orbist_trace::skip!("Delegates to transition_terminal, which records the revocation");
        self.transition_terminal(request_id, EnrollmentStatus::Revoked, now)
    }

    fn transition_terminal(
        &mut self,
        request_id: &str,
        target: EnrollmentStatus,
        now: Timestamp,
    ) -> Result<EnrollmentSummary, EnrollmentError> {
        orbist_trace::event!("enrollment.terminal", "request": request_id);
        self.require_enrollment_authority()?;
        let mut record = self
            .load_enrollment(request_id)?
            .ok_or(EnrollmentError::NotFound)?;
        if matches!(
            record.status,
            EnrollmentStatus::Consumed | EnrollmentStatus::Revoked | EnrollmentStatus::Denied
        ) {
            return Err(EnrollmentError::AlreadyDecided(record.status));
        }
        if let Some(offer_id) = record.offer_id {
            match self.revoke_offer(&offer_id) {
                Ok(()) | Err(Refusal::UnknownCredential | Refusal::CredentialReused) => {}
                Err(_) => return Err(EnrollmentError::StorageUnavailable),
            }
        }
        record.status = target;
        record.decided_at = Some(now);
        record.pending_handoff = None;
        self.commit(&[record.change(now)?])
            .map_err(|_| EnrollmentError::StorageUnavailable)?;
        Ok(record.summary(now))
    }

    pub fn retrieve_enrollment(
        &mut self,
        retrieval: &EnrollmentRetrieval,
        now: Timestamp,
    ) -> Result<EnrollmentResponse, EnrollmentError> {
        orbist_trace::event!("enrollment.retrieved", "request": retrieval.request_id);
        self.require_enrollment_authority()?;
        let mut record = self
            .load_enrollment(&retrieval.request_id)?
            .ok_or(EnrollmentError::NotFound)?;
        if !ct_str_eq(&retrieval.home_fingerprint, &self.identity.node_key.0) {
            return Err(EnrollmentError::WrongHome);
        }
        if !bool::from(retrieval.proof.device_key.ct_eq(&record.device_key)) {
            return Err(EnrollmentError::WrongIdentity);
        }
        let digest = retrieval_digest(
            &retrieval.request_id,
            &retrieval.home_fingerprint,
            retrieval.operation,
            &retrieval.retrieval_nonce,
            retrieval.requested_at,
        )?;
        let transcript = Transcript {
            nonce: &digest,
            identity: &record.worker,
            role: record.requested_role,
        };
        if !retrieval.proof.verifies(&transcript) {
            return Err(EnrollmentError::InvalidSignature);
        }
        if record.seen_nonces.contains(&retrieval.retrieval_nonce) {
            return Err(EnrollmentError::ReplayDetected);
        }
        if self
            .members
            .get(&record.worker.node_key)
            .is_some_and(|member| member.revoked)
        {
            return Err(EnrollmentError::Revoked);
        }
        match retrieval.operation {
            EnrollmentRetrievalOp::Status => {
                let effective = record.effective_status(now);
                record.record_nonce(retrieval.retrieval_nonce);
                self.commit(&[record.change(now)?])
                    .map_err(|_| EnrollmentError::StorageUnavailable)?;
                Ok(EnrollmentResponse::Status {
                    request_id: record.request_id,
                    status: effective,
                    approved_role: record.approved_role,
                    approved_profile: record.approved_profile,
                    expires_at: record.expires_at,
                })
            }
            EnrollmentRetrievalOp::Claim => {
                match record.status {
                    EnrollmentStatus::Revoked => return Err(EnrollmentError::Revoked),
                    EnrollmentStatus::Denied => return Err(EnrollmentError::Denied),
                    EnrollmentStatus::Consumed => return Err(EnrollmentError::AlreadyConsumed),
                    EnrollmentStatus::Pending => {
                        if now >= record.expires_at {
                            return Err(EnrollmentError::Expired);
                        }
                        return Err(EnrollmentError::NotApproved);
                    }
                    EnrollmentStatus::Expired => return Err(EnrollmentError::Expired),
                    EnrollmentStatus::Approved => {}
                }
                if now >= record.expires_at {
                    return Err(EnrollmentError::Expired);
                }
                let handoff = record
                    .pending_handoff
                    .take()
                    .ok_or(EnrollmentError::AlreadyConsumed)?;
                if now >= handoff.offer.expires_at {
                    return Err(EnrollmentError::Expired);
                }
                record.status = EnrollmentStatus::Consumed;
                record.consumed_at = Some(now);
                record.record_nonce(retrieval.retrieval_nonce);
                self.commit(&[record.change(now)?])
                    .map_err(|_| EnrollmentError::StorageUnavailable)?;
                Ok(EnrollmentResponse::Handoff(Box::new(handoff)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use orbist_protocol::{
        Advertisement, Message, NodeKey, PairingAccept, ProtocolVersion, TailnetId,
    };
    use orbist_store::Store;

    use super::*;

    fn home_id() -> PeerIdentity {
        PeerIdentity {
            node_key: NodeKey("home-fingerprint-001".to_owned()),
            tailnet_id: TailnetId("keyed".to_owned()),
            device_name: "home".to_owned(),
        }
    }

    fn worker_id(fingerprint: &str, name: &str) -> PeerIdentity {
        PeerIdentity {
            node_key: NodeKey(fingerprint.to_owned()),
            tailnet_id: TailnetId("keyed".to_owned()),
            device_name: name.to_owned(),
        }
    }

    fn open_coordinator(path: &std::path::Path) -> Result<Coordinator, Box<dyn std::error::Error>> {
        let store = Store::open(path)?;
        Ok(Coordinator::restore(
            home_id(),
            SocketAddr::from(([127, 0, 0, 1], 4100)),
            store,
        )?)
    }

    fn scratch_db(name: &str) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!(
            "orbist-fleet-enroll-{name}-{}-{}",
            std::process::id(),
            nonce()?[0]
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(dir.join("home.redb"))
    }

    fn complete_handoff_pairing(
        home: &mut Coordinator,
        worker: &PeerIdentity,
        worker_key: &DeviceKey,
        handoff: &EnrollmentHandoff,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut session = home.open(worker.clone())?;
        let Message::Challenge { nonce: challenge } = session.challenge() else {
            return Err("expected challenge".into());
        };
        let proof = worker_key.prove(&Transcript {
            nonce: &challenge,
            identity: worker,
            role: handoff.role,
        })?;
        let welcome = home.receive(
            &mut session,
            Message::PairingAccept(PairingAccept {
                offer_id: handoff.offer.offer_id,
                secret: handoff.offer.secret,
                role: handoff.role,
                advertisement: Advertisement::new(ProtocolVersion::CURRENT, &["heartbeat"]),
                proof,
            }),
            Timestamp(5_000),
        )?;
        assert!(matches!(
            welcome,
            Message::Welcome {
                role: Role::Worker,
                ..
            }
        ));
        assert_eq!(home.confirms(worker), Ok(()));
        Ok(())
    }

    #[test]
    fn unattended_approve_claim_once_and_complete_pairing() -> Result<(), Box<dyn std::error::Error>>
    {
        let db = scratch_db("happy")?;
        let mut home = open_coordinator(&db)?;
        let worker_key = DeviceKey::generate()?;
        let worker = worker_id("worker-fp-alpha", "vps-alpha");
        let req_id = generate_request_id()?;
        let request = EnrollmentRequest::sign(
            &worker_key,
            EnrollmentDraft {
                request_id: req_id.clone(),
                home_fingerprint: home.identity().node_key.0.clone(),
                worker: worker.clone(),
                requested_role: Role::Worker,
                requested_profile: WorkerProfile::standard_worker(),
                created_at: Timestamp(1_000),
                expires_at: Timestamp(1_000 + DEFAULT_ENROLLMENT_TTL_MS),
            },
        )?;

        let submitted = home.submit_enrollment(&request, Timestamp(1_000))?;
        let EnrollmentResponse::Submitted {
            compare_code: code,
            status,
            ..
        } = submitted
        else {
            return Err("expected submitted response".into());
        };
        assert_eq!(status, EnrollmentStatus::Pending);
        assert_eq!(code, request.compare_code());
        assert_eq!(
            home.confirms(&worker),
            Err(orbist_protocol::Refusal::NotEnrolled)
        );

        let approval = EnrollmentApproval {
            request_id: req_id.clone(),
            worker_fingerprint: worker.node_key.0.clone(),
            compare_code: code.to_lowercase(),
            role: Role::Worker,
            profile: WorkerProfile::explicit_only_worker(),
            approver_device: "trusted-laptop".to_owned(),
        };
        let summary = home.approve_enrollment(&approval, Timestamp(2_000))?;
        assert_eq!(summary.status, EnrollmentStatus::Approved);
        assert_eq!(
            summary.approved_profile,
            Some(WorkerProfile::explicit_only_worker())
        );

        drop(home);
        let mut home = open_coordinator(&db)?;

        let claim = EnrollmentRetrieval::sign(
            &worker_key,
            req_id.clone(),
            home.identity().node_key.0.clone(),
            &worker,
            Role::Worker,
            EnrollmentRetrievalOp::Claim,
            Timestamp(3_000),
        )?;
        let claimed = home.retrieve_enrollment(&claim, Timestamp(3_000))?;
        let EnrollmentResponse::Handoff(handoff) = claimed else {
            return Err("expected handoff response".into());
        };
        assert_eq!(handoff.role, Role::Worker);
        assert_eq!(handoff.profile, WorkerProfile::explicit_only_worker());

        let replay = EnrollmentRetrieval::sign(
            &worker_key,
            req_id.clone(),
            home.identity().node_key.0.clone(),
            &worker,
            Role::Worker,
            EnrollmentRetrievalOp::Claim,
            Timestamp(4_000),
        )?;
        assert_eq!(
            home.retrieve_enrollment(&replay, Timestamp(4_000)),
            Err(EnrollmentError::AlreadyConsumed)
        );

        complete_handoff_pairing(&mut home, &worker, &worker_key, &handoff)
    }

    #[test]
    fn rejects_wrong_key_bad_compare_code_expiry_and_revocation()
    -> Result<(), Box<dyn std::error::Error>> {
        let db = scratch_db("refusals")?;
        let mut home = open_coordinator(&db)?;
        let worker_key = DeviceKey::generate()?;
        let attacker_key = DeviceKey::generate()?;
        let worker = worker_id("worker-fp-beta", "vps-beta");
        let req_id = generate_request_id()?;
        let request = EnrollmentRequest::sign(
            &worker_key,
            EnrollmentDraft {
                request_id: req_id.clone(),
                home_fingerprint: home.identity().node_key.0.clone(),
                worker: worker.clone(),
                requested_role: Role::Worker,
                requested_profile: WorkerProfile::standard_worker(),
                created_at: Timestamp(1_000),
                expires_at: Timestamp(10_000),
            },
        )?;
        home.submit_enrollment(&request, Timestamp(1_000))?;

        let bad_code = EnrollmentApproval {
            request_id: req_id.clone(),
            worker_fingerprint: worker.node_key.0.clone(),
            compare_code: "0000-0000-0000".to_owned(),
            role: Role::Worker,
            profile: WorkerProfile::standard_worker(),
            approver_device: "trusted-laptop".to_owned(),
        };
        assert_eq!(
            home.approve_enrollment(&bad_code, Timestamp(2_000)),
            Err(EnrollmentError::CompareCodeMismatch)
        );

        let bad_fp = EnrollmentApproval {
            request_id: req_id.clone(),
            worker_fingerprint: "wrong-fingerprint".to_owned(),
            compare_code: request.compare_code(),
            role: Role::Worker,
            profile: WorkerProfile::standard_worker(),
            approver_device: "trusted-laptop".to_owned(),
        };
        assert_eq!(
            home.approve_enrollment(&bad_fp, Timestamp(2_000)),
            Err(EnrollmentError::WrongIdentity)
        );

        let expired_ok = EnrollmentApproval {
            request_id: req_id.clone(),
            worker_fingerprint: worker.node_key.0.clone(),
            compare_code: request.compare_code(),
            role: Role::Worker,
            profile: WorkerProfile::standard_worker(),
            approver_device: "trusted-laptop".to_owned(),
        };
        assert_eq!(
            home.approve_enrollment(&expired_ok, Timestamp(10_000)),
            Err(EnrollmentError::Expired)
        );

        home.approve_enrollment(&expired_ok, Timestamp(3_000))?;

        let wrong_key_claim = EnrollmentRetrieval::sign(
            &attacker_key,
            req_id.clone(),
            home.identity().node_key.0.clone(),
            &worker,
            Role::Worker,
            EnrollmentRetrievalOp::Claim,
            Timestamp(4_000),
        )?;
        assert_eq!(
            home.retrieve_enrollment(&wrong_key_claim, Timestamp(4_000)),
            Err(EnrollmentError::WrongIdentity)
        );

        home.revoke_enrollment(&req_id, Timestamp(5_000))?;
        let revoked_claim = EnrollmentRetrieval::sign(
            &worker_key,
            req_id,
            home.identity().node_key.0.clone(),
            &worker,
            Role::Worker,
            EnrollmentRetrievalOp::Claim,
            Timestamp(6_000),
        )?;
        assert_eq!(
            home.retrieve_enrollment(&revoked_claim, Timestamp(6_000)),
            Err(EnrollmentError::Revoked)
        );
        Ok(())
    }
}
