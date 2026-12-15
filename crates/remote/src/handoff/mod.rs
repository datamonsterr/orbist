use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime};

mod validate;
pub use validate::{LinkPaths, SensitivePathPolicy, escapes, safe_path};
mod receipt;
pub use receipt::{Phase, Receipt};
#[cfg(test)]
mod tests;

pub const MAX_HANDOFF_PACK_BYTES: usize = 32 * 1024 * 1024;
pub const HANDOFF_CHUNK_BYTES: usize = 512 * 1024;
pub const HANDOFF_STAGING_TTL: Duration = Duration::from_secs(15 * 60);
pub const MAX_TRANSCRIPT_LINES: usize = 1000;
pub const MAX_TRANSCRIPT_BYTES: usize = 512 * 1024;
const MAX_PREREQUISITES: usize = 64;
const MANIFEST_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffRefusal {
    InvalidHandoff,
    PackTooLarge,
    ChecksumMismatch,
    StagingExpired,
    KeyConflict,
}
#[derive(Debug, Clone)]
pub struct HandoffError {
    pub refusal: HandoffRefusal,
    pub detail: String,
}

impl HandoffError {
    pub fn new(refusal: HandoffRefusal, detail: impl Into<String>) -> Self {
        Self {
            refusal,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for HandoffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}
impl std::error::Error for HandoffError {}
fn invalid(detail: impl Into<String>) -> HandoffError {
    HandoffError::new(HandoffRefusal::InvalidHandoff, detail)
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in digest(&SHA256, bytes).as_ref() {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 15) as usize] as char);
    }
    out
}

fn hex_valid(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranscriptSlice {
    pub lines: Vec<String>,
    pub truncated: bool,
}

impl TranscriptSlice {
    pub fn validate(&self) -> Result<(), HandoffError> {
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
    pub snapshot: String,
    pub source_branch: Option<String>,
    pub pack_bytes: u64,
    pub pack_sha256: String,
    pub chunk_bytes: u32,
    pub chunk_sha256: Vec<String>,
    pub transcript: TranscriptSlice,
}

impl HandoffManifest {
    pub fn chunk_count(&self) -> usize {
        usize::try_from(self.pack_bytes)
            .unwrap_or(usize::MAX)
            .div_ceil(HANDOFF_CHUNK_BYTES)
    }

    pub fn chunk_len(&self, index: usize) -> usize {
        let total = usize::try_from(self.pack_bytes).unwrap_or(usize::MAX);
        total
            .saturating_sub(index.saturating_mul(HANDOFF_CHUNK_BYTES))
            .min(HANDOFF_CHUNK_BYTES)
    }

    pub fn validate(&self) -> Result<(), HandoffError> {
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
        if self.handoff_id.len() != 36
            || !self.handoff_id.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
            })
        {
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
    manifest: HandoffManifest,
    bytes: Vec<u8>,
}

impl VerifiedPack {
    pub fn manifest(&self) -> &HandoffManifest {
        &self.manifest
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn verify(&self) -> Result<(), HandoffError> {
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
fn expired(created_at: SystemTime, now: SystemTime) -> bool {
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
        if expired(self.created_at, now) {
            return Err(HandoffError::new(
                HandoffRefusal::StagingExpired,
                "Handoff staging expired.",
            ));
        }
        Ok(())
    }
    pub fn accept(&mut self, chunk: HandoffChunk, now: SystemTime) -> Result<(), HandoffError> {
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
    pub fn missing(&self) -> Vec<u32> {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, chunk)| chunk.is_none())
            .map(|(i, _)| i as u32)
            .collect()
    }
    pub fn finish(&self, now: SystemTime) -> Result<VerifiedPack, HandoffError> {
        self.live(now)?;
        let mut bytes = Vec::with_capacity(self.manifest.pack_bytes as usize);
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
