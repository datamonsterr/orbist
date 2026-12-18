pub mod coding_tools;
pub mod deployment;
mod drift;
pub mod home;
pub mod import;
pub mod inherited;
mod provision;
mod session;
mod system;
mod template;
mod verify;

use std::io;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use drift::{DriftEntry, DriftOutcome, DriftPolicy, ManagedKind, reconcile_drift};
pub use provision::{
    HostPackageManager, InstalledArtifact, ProvisionOutcome, ensure_inside_workspace,
    provision_host_package, provision_local_tool, validate_relative_path,
};
pub use session::{
    OwnedWrite, RollbackOutcome, RollbackReport, SessionProgress, SessionState, SetupGrants,
    SetupSession, SetupStep, StepReceipt, StepRecord, StepStatus,
};
pub use system::SystemPackages;
pub use template::{
    BindingPolicy, LayerSource, LayerSpec, OverriddenLayer, PlatformSubstitution,
    ResolvedPermission, ResolvedPlan, ResolvedSetting, ResolvedTool, ToolSpec, device_layers,
    resolve_template, to_effective_settings,
};
pub use verify::{
    FsReadinessVerifier, PermissionExpectation, ReadinessFailure, ReadinessReport, ReadinessSpec,
    ReadinessVerifier, VersionExpectation,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetOs {
    MacOs,
    Linux,
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepScope {
    LocalWorkspace,
    SystemPrivilege,
    Destructive,
    NewTrust,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentKind {
    SystemPrivilege,
    Destructive,
    NewTrust,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldReason {
    ConsentRequired(ConsentKind),
    UnsupportedPlatform { os: TargetOs, target: String },
    PolicyRestricted { detail: String },
}

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("path escapes isolated workspace: {0}")]
    PathEscape(String),
    #[error("content digest does not match pinned sha256")]
    DigestMismatch,
    #[error("unknown setup step: {0}")]
    UnknownStep(String),
    #[error("host package operation failed: {0}")]
    HostPackage(String),
    #[error(transparent)]
    Journal(#[from] orbist_fleet::ReplicaError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[must_use]
pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
