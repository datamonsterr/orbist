use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    SetupError, ensure_inside_workspace, provision::write_atomic_in_workspace, sha256_bytes,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedKind {
    ApprovedTool,
    AmbiguousDotfile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriftPolicy {
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriftEntry {
    pub step_id: String,
    pub relative_path: PathBuf,
    pub kind: ManagedKind,
    pub expected_digest: [u8; 32],
    pub expected_content: Vec<u8>,
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftOutcome {
    Unchanged {
        relative_path: PathBuf,
    },
    Repaired {
        relative_path: PathBuf,
    },
    NeedsReview {
        relative_path: PathBuf,
        expected_digest: [u8; 32],
        actual_digest: Option<[u8; 32]>,
    },
    Disabled {
        relative_path: PathBuf,
    },
}

pub fn reconcile_drift(
    workspace: &Path,
    entries: &[DriftEntry],
    policy: &DriftPolicy,
) -> Result<Vec<DriftOutcome>, SetupError> {
    let mut outcomes = Vec::with_capacity(entries.len());

    for entry in entries {
        if !policy.enabled {
            outcomes.push(DriftOutcome::Disabled {
                relative_path: entry.relative_path.clone(),
            });
            continue;
        }

        let target = ensure_inside_workspace(workspace, &entry.relative_path)?;
        let actual_digest = match fs::read(&target) {
            Ok(bytes) => Some(sha256_bytes(&bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };

        if actual_digest == Some(entry.expected_digest) {
            outcomes.push(DriftOutcome::Unchanged {
                relative_path: entry.relative_path.clone(),
            });
            continue;
        }

        match entry.kind {
            ManagedKind::ApprovedTool => {
                if sha256_bytes(&entry.expected_content) != entry.expected_digest {
                    return Err(SetupError::DigestMismatch);
                }
                let _ = write_atomic_in_workspace(
                    workspace,
                    &entry.relative_path,
                    &entry.expected_content,
                    entry.executable,
                )?;
                outcomes.push(DriftOutcome::Repaired {
                    relative_path: entry.relative_path.clone(),
                });
            }
            ManagedKind::AmbiguousDotfile => {
                outcomes.push(DriftOutcome::NeedsReview {
                    relative_path: entry.relative_path.clone(),
                    expected_digest: entry.expected_digest,
                    actual_digest,
                });
            }
        }
    }

    Ok(outcomes)
}
