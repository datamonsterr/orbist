use std::collections::BTreeSet;

use orbist_fleet::hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::{
    UpdateHost,
    manifest::{Artifact, ArtifactKind, ReleaseManifest, release_version},
};

pub(super) const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum Rejection {
    #[error("unknown schema")]
    Schema,
    #[error("unsigned metadata")]
    UnsignedMetadata,
    #[error("insecure release notes URL")]
    InsecureNotes,
    #[error("guided migration")]
    GuidedMigration,
    #[error("no artifact")]
    NoArtifact,
    #[error("duplicate target")]
    DuplicateTarget,
    #[error("wrong OS")]
    Os,
    #[error("wrong architecture")]
    Architecture,
    #[error("insufficient space")]
    Space,
    #[error("wrong digest")]
    Digest,
    #[error("invalid platform signature")]
    PlatformSignature,
    #[error("incompatible records")]
    IncompatibleRecords,
}

pub(super) fn verify(
    raw: &str,
    offered: &ReleaseManifest,
    installed: &str,
    host: &mut impl UpdateHost,
) -> Result<(), Rejection> {
    if offered.schema_version != SCHEMA {
        return Err(Rejection::Schema);
    }
    if !host.metadata_signed(raw) {
        return Err(Rejection::UnsignedMetadata);
    }
    if !offered.release_notes_url.starts_with("https://") {
        return Err(Rejection::InsecureNotes);
    }
    let supported = release_version(installed)
        .zip(release_version(&offered.min_supported_version))
        .is_some_and(|(current, minimum)| current >= minimum);
    if !supported {
        return Err(Rejection::GuidedMigration);
    }
    fetch(offered, host)?;
    if !host.reads_current_data(&offered.version) {
        return Err(Rejection::IncompatibleRecords);
    }
    Ok(())
}

pub(super) fn fetch(
    offered: &ReleaseManifest,
    host: &mut impl UpdateHost,
) -> Result<Vec<u8>, Rejection> {
    let artifact = target(&offered.artifacts, &host.target(), host.artifact_kind())?;
    let bytes = host.download(&artifact.url).ok_or(Rejection::NoArtifact)?;
    if u64::try_from(bytes.len()).map_or(true, |size| size > host.free_bytes()) {
        return Err(Rejection::Space);
    }
    if hex(&Sha256::digest(&bytes)) != artifact.sha256 {
        return Err(Rejection::Digest);
    }
    if !host.platform_signed(&bytes) {
        return Err(Rejection::PlatformSignature);
    }
    Ok(bytes)
}

fn target<'a>(
    artifacts: &'a [Artifact],
    (os, arch): &(String, String),
    kind: ArtifactKind,
) -> Result<&'a Artifact, Rejection> {
    if artifacts.is_empty() {
        return Err(Rejection::NoArtifact);
    }
    let mut targets = BTreeSet::new();
    if !artifacts
        .iter()
        .all(|artifact| targets.insert((&artifact.os, &artifact.arch, artifact.kind)))
    {
        return Err(Rejection::DuplicateTarget);
    }
    let same_os: Vec<&Artifact> = artifacts
        .iter()
        .filter(|artifact| artifact.os == *os)
        .collect();
    if same_os.is_empty() {
        return Err(Rejection::Os);
    }
    if !same_os.iter().any(|artifact| artifact.arch == *arch) {
        return Err(Rejection::Architecture);
    }
    same_os
        .into_iter()
        .find(|artifact| artifact.arch == *arch && artifact.kind == kind)
        .ok_or(Rejection::NoArtifact)
}
