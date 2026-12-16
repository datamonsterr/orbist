use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::time::{Duration, SystemTime};

mod validate;
pub use validate::{LinkPaths, SensitivePathPolicy, escapes, safe_path};
mod receipt;
pub use receipt::{Phase, Receipt};
mod staging;
pub use staging::{DiskStaging, staging_root, sweep_expired};
#[cfg(test)]
mod tests;

pub const MAX_HANDOFF_PACK_BYTES: usize = 32 * 1024 * 1024;
pub const HANDOFF_CHUNK_BYTES: usize = 512 * 1024;
pub const HANDOFF_STAGING_TTL: Duration = Duration::from_mins(15);
pub const MAX_TRANSCRIPT_LINES: usize = 1000;
pub const MAX_TRANSCRIPT_BYTES: usize = 512 * 1024;
pub const MAX_DESTINATION_HAVES: usize = 32;
pub const MAX_HANDOFF_COMMITS: usize = 2000;
pub const MANIFEST_VERSION: u32 = 1;
const MAX_PREREQUISITES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffRefusal {
    NoCommonAncestor,
    PackTooLarge,
    ChecksumMismatch,
    SymlinkEscape,
    SensitivePathBlocked,
    DestinationDirty,
    FilteredContent,
    UnsupportedWorkspace,
    Submodule,
    InvalidHandoff,
    StagingExpired,
    WorkspaceBusy,
    KeyConflict,
    Failed,
}

impl HandoffRefusal {
    #[must_use]
    pub fn code(self) -> &'static str {
        orbist_trace::skip!(
            "HandoffRefusal::code is an internal helper of the handoff pack handling with no externally visible transition of its own"
        );
        match self {
            Self::NoCommonAncestor => "no_common_ancestor",
            Self::PackTooLarge => "pack_too_large",
            Self::ChecksumMismatch => "checksum_mismatch",
            Self::SymlinkEscape => "symlink_escape",
            Self::SensitivePathBlocked => "sensitive_path_blocked",
            Self::DestinationDirty => "destination_dirty",
            Self::FilteredContent => "filtered_content",
            Self::Submodule => "submodule",
            Self::UnsupportedWorkspace => "unsupported_workspace",
            Self::InvalidHandoff => "invalid_handoff",
            Self::StagingExpired => "staging_expired",
            Self::WorkspaceBusy => "workspace_busy",
            Self::KeyConflict => "key_conflict",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HandoffError {
    pub refusal: HandoffRefusal,
    pub detail: String,
    pub busy: Vec<String>,
}

impl HandoffError {
    pub fn new(refusal: HandoffRefusal, detail: impl Into<String>) -> Self {
        orbist_trace::skip!(
            "HandoffError::new only constructs a handoff pack handling value with no transition to record"
        );
        Self {
            refusal,
            detail: detail.into(),
            busy: Vec::new(),
        }
    }
}

impl std::fmt::Display for HandoffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        orbist_trace::skip!(
            "<HandoffError as std :: fmt :: Display>::fmt only renders text for display or debug output and changes no state"
        );
        write!(f, "{}: {}", self.refusal.code(), self.detail)
    }
}

impl std::error::Error for HandoffError {}

fn invalid(detail: impl Into<String>) -> HandoffError {
    orbist_trace::skip!(
        "invalid is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    HandoffError::new(HandoffRefusal::InvalidHandoff, detail)
}

#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    orbist_trace::skip!(
        "sha256_hex handles key, proof or sensitive-path material so recording it could leak secrets; it is deterministic with no transition"
    );
    let mut out = String::with_capacity(64);
    for &b in digest(&SHA256, bytes).as_ref() {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 15) as usize] as char);
    }
    out
}

#[must_use]
pub fn hex_valid(value: &str, len: usize) -> bool {
    orbist_trace::skip!(
        "hex_valid is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[must_use]
pub fn is_valid_uuid(value: &str) -> bool {
    orbist_trace::skip!(
        "is_valid_uuid is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
    );
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

pub fn generate_handoff_id() -> Result<String, HandoffError> {
    orbist_trace::skip!(
        "generate_handoff_id is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| HandoffError::new(HandoffRefusal::Failed, "Cannot generate handoff id."))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut out = String::with_capacity(36);
    for (idx, byte) in bytes.iter().enumerate() {
        if matches!(idx, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        write!(out, "{byte:02x}").map_err(|_| {
            HandoffError::new(HandoffRefusal::Failed, "Cannot generate handoff id.")
        })?;
    }
    Ok(out)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranscriptSlice {
    pub lines: Vec<String>,
    pub truncated: bool,
}

impl TranscriptSlice {
    #[must_use]
    pub fn tail(lines: &[String]) -> Self {
        orbist_trace::skip!(
            "TranscriptSlice::tail is an internal helper of the handoff pack handling with no externally visible transition of its own"
        );
        let mut kept = Vec::new();
        let mut bytes = 0usize;
        let mut truncated = false;
        'lines: for line in lines.iter().rev() {
            let parts: Vec<String> = line.split('\n').map(|p| p.replace('\r', "")).collect();
            for part in parts.into_iter().rev() {
                if kept.len() == MAX_TRANSCRIPT_LINES
                    || bytes + part.len() + 1 > MAX_TRANSCRIPT_BYTES
                {
                    truncated = true;
                    break 'lines;
                }
                bytes += part.len() + 1;
                kept.push(part);
            }
        }
        kept.reverse();
        Self {
            lines: kept,
            truncated,
        }
    }

    pub fn validate(&self) -> Result<(), HandoffError> {
        orbist_trace::skip!(
            "TranscriptSlice::validate is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        let bytes: usize = self.lines.iter().map(|l| l.len() + 1).sum();
        if self.lines.len() > MAX_TRANSCRIPT_LINES || bytes > MAX_TRANSCRIPT_BYTES {
            return Err(invalid(format!(
                "The transcript slice has {} lines and {bytes} bytes; at most {MAX_TRANSCRIPT_LINES} lines and {MAX_TRANSCRIPT_BYTES} bytes travel.",
                self.lines.len()
            )));
        }
        if self.lines.iter().any(|l| l.contains(['\n', '\r'])) {
            return Err(invalid("A transcript line holds a line break."));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffManifest {
    pub version: u32,
    pub handoff_id: String,
    pub object_format: String,
    pub prerequisites: Vec<String>,
    pub tip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<String>,
    pub snapshot: String,
    pub source_branch: Option<String>,
    pub pack_bytes: u64,
    pub pack_sha256: String,
    pub chunk_bytes: u32,
    pub chunk_sha256: Vec<String>,
    pub transcript: TranscriptSlice,
}

impl HandoffManifest {
    #[must_use]
    pub fn chunk_count(&self) -> usize {
        orbist_trace::skip!(
            "HandoffManifest::chunk_count is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        usize::try_from(self.pack_bytes)
            .unwrap_or(usize::MAX)
            .div_ceil(HANDOFF_CHUNK_BYTES)
    }

    #[must_use]
    pub fn chunk_len(&self, index: usize) -> usize {
        orbist_trace::skip!(
            "HandoffManifest::chunk_len is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        let total = usize::try_from(self.pack_bytes).unwrap_or(usize::MAX);
        total
            .saturating_sub(index.saturating_mul(HANDOFF_CHUNK_BYTES))
            .min(HANDOFF_CHUNK_BYTES)
    }

    pub fn validate(&self) -> Result<(), HandoffError> {
        orbist_trace::skip!(
            "HandoffManifest::validate is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        if self.pack_bytes > MAX_HANDOFF_PACK_BYTES as u64 {
            return Err(HandoffError::new(
                HandoffRefusal::PackTooLarge,
                format!(
                    "The pack is {} bytes; a handoff carries at most {MAX_HANDOFF_PACK_BYTES} bytes.",
                    self.pack_bytes
                ),
            ));
        }
        let bad = |what: &str| Err(invalid(format!("Invalid handoff manifest: {what}.")));
        if self.version != MANIFEST_VERSION {
            return bad("unsupported version");
        }
        if !is_valid_uuid(&self.handoff_id) {
            return bad("handoff id");
        }
        let oid_len = match self.object_format.as_str() {
            "sha1" => 40,
            "sha256" => 64,
            _ => return bad("object format"),
        };
        if self.prerequisites.is_empty()
            || self.prerequisites.len() > MAX_PREREQUISITES
            || self
                .prerequisites
                .iter()
                .enumerate()
                .any(|(i, id)| self.prerequisites[..i].contains(id))
            || !self.prerequisites.iter().all(|p| hex_valid(p, oid_len))
            || !hex_valid(&self.tip, oid_len)
            || !hex_valid(&self.snapshot, oid_len)
            || self
                .staged
                .as_deref()
                .is_some_and(|s| !hex_valid(s, oid_len))
        {
            return bad("commit ids");
        }
        if self.pack_bytes == 0
            || self.chunk_bytes as usize != HANDOFF_CHUNK_BYTES
            || self.chunk_sha256.len() != self.chunk_count()
            || !self.chunk_sha256.iter().all(|c| hex_valid(c, 64))
            || !hex_valid(&self.pack_sha256, 64)
        {
            return bad("pack size or checksums");
        }
        if self
            .source_branch
            .as_ref()
            .is_some_and(|b| b.is_empty() || b.len() > 255 || b.chars().any(char::is_control))
        {
            return bad("source branch");
        }
        self.transcript.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffChunk {
    pub handoff_id: String,
    pub index: u32,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

pub struct VerifiedPack {
    pub(crate) manifest: HandoffManifest,
    pub(crate) bytes: Vec<u8>,
}

impl VerifiedPack {
    #[must_use]
    pub fn manifest(&self) -> &HandoffManifest {
        orbist_trace::skip!(
            "VerifiedPack::manifest is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        &self.manifest
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        orbist_trace::skip!(
            "VerifiedPack::bytes is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        &self.bytes
    }

    pub fn verify(&self) -> Result<(), HandoffError> {
        orbist_trace::skip!(
            "VerifiedPack::verify is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        if self.bytes.len() as u64 != self.manifest.pack_bytes
            || sha256_hex(&self.bytes) != self.manifest.pack_sha256
        {
            return Err(HandoffError::new(
                HandoffRefusal::ChecksumMismatch,
                "The pack does not match its manifest.",
            ));
        }
        Ok(())
    }
}

pub(crate) fn expired(created_at: SystemTime, now: SystemTime) -> bool {
    orbist_trace::skip!(
        "expired is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
    );
    match now.duration_since(created_at) {
        Ok(age) => age > HANDOFF_STAGING_TTL,
        Err(ahead) => ahead.duration() > HANDOFF_STAGING_TTL,
    }
}

pub struct HandoffStaging {
    manifest: HandoffManifest,
    created_at: SystemTime,
    chunks: Vec<Option<Vec<u8>>>,
}

impl HandoffStaging {
    pub fn open(
        manifest: HandoffManifest,
        created_at: SystemTime,
        now: SystemTime,
    ) -> Result<Self, HandoffError> {
        orbist_trace::skip!(
            "HandoffStaging::open is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        manifest.validate()?;
        let stage = Self {
            chunks: vec![None; manifest.chunk_count()],
            manifest,
            created_at,
        };
        stage.live(now)?;
        Ok(stage)
    }

    fn live(&self, now: SystemTime) -> Result<(), HandoffError> {
        orbist_trace::skip!(
            "HandoffStaging::live is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        if expired(self.created_at, now) {
            return Err(HandoffError::new(
                HandoffRefusal::StagingExpired,
                "Handoff staging expired.",
            ));
        }
        Ok(())
    }

    pub fn accept(&mut self, chunk: HandoffChunk, now: SystemTime) -> Result<(), HandoffError> {
        orbist_trace::skip!(
            "HandoffStaging::accept is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        self.live(now)?;
        if chunk.handoff_id != self.manifest.handoff_id {
            return Err(invalid("The chunk belongs to another handoff."));
        }
        let index = chunk.index as usize;
        let Some(expected) = self.manifest.chunk_sha256.get(index) else {
            return Err(invalid(format!(
                "Chunk {index} is past the end of the pack."
            )));
        };
        if chunk.bytes.len() != self.manifest.chunk_len(index)
            || chunk.sha256 != *expected
            || sha256_hex(&chunk.bytes) != *expected
        {
            return Err(HandoffError::new(
                HandoffRefusal::ChecksumMismatch,
                format!("Chunk {index} does not match its SHA-256; send it again."),
            ));
        }

        self.chunks[index] = Some(chunk.bytes);
        Ok(())
    }

    #[must_use]
    pub fn missing(&self) -> Vec<u32> {
        orbist_trace::skip!(
            "HandoffStaging::missing is a read-only or arithmetic helper for the handoff pack handling; its caller records any transition"
        );
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, chunk)| chunk.is_none())
            .filter_map(|(i, _)| u32::try_from(i).ok())
            .collect()
    }

    pub fn finish(&self, now: SystemTime) -> Result<VerifiedPack, HandoffError> {
        orbist_trace::skip!(
            "HandoffStaging::finish is a deterministic or low-level step of the handoff pack handling and its owning caller records the resulting state change"
        );
        self.live(now)?;
        let capacity = usize::try_from(self.manifest.pack_bytes).unwrap_or(0);
        let mut bytes = Vec::with_capacity(capacity);
        for chunk in &self.chunks {
            bytes.extend_from_slice(
                chunk
                    .as_ref()
                    .ok_or_else(|| invalid("Missing handoff chunk."))?,
            );
        }
        let pack = VerifiedPack {
            manifest: self.manifest.clone(),
            bytes,
        };
        pack.verify()?;
        Ok(pack)
    }
}
