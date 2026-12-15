use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use orbist_fleet::Durable;
use serde::{Deserialize, Serialize};

use crate::journal;

use super::{
    ConsentKind, HoldReason, HostPackageManager, ManagedKind, ProvisionOutcome, ReadinessReport,
    ReadinessSpec, ReadinessVerifier, SetupError, ensure_inside_workspace,
    provision::{provision_host_package, provision_local_tool, write_atomic_in_workspace},
    sha256_bytes,
    verify::evaluate_readiness,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Pending,
    InProgress,
    Paused,
    Ready,
    Failed,
    RolledBack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    InFlight,
    Completed,
    Held(HoldReason),
    Failed(String),
    RolledBack,
    RollbackConflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupStep {
    LocalTool {
        id: String,
        name: String,
        version: String,
        sha256: [u8; 32],
        content: Vec<u8>,
    },
    HostPackage {
        id: String,
        name: String,
        version: String,
    },
    WriteFile {
        id: String,
        relative_path: PathBuf,
        content: Vec<u8>,
        executable: bool,
        kind: ManagedKind,
    },
    Destructive {
        id: String,
        description: String,
    },
    TrustBoundary {
        id: String,
        target: String,
    },
}

impl SetupStep {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::LocalTool { id, .. }
            | Self::HostPackage { id, .. }
            | Self::WriteFile { id, .. }
            | Self::Destructive { id, .. }
            | Self::TrustBoundary { id, .. } => id,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupGrants {
    pub allow_local_workspace: bool,
    pub consented_steps: BTreeMap<String, BTreeSet<ConsentKind>>,
}

impl SetupGrants {
    #[must_use]
    pub fn local_only() -> Self {
        Self {
            allow_local_workspace: true,
            consented_steps: BTreeMap::new(),
        }
    }

    pub fn grant_consent(&mut self, step_id: impl Into<String>, kind: ConsentKind) {
        self.consented_steps
            .entry(step_id.into())
            .or_default()
            .insert(kind);
    }

    #[must_use]
    pub fn has_consent(&self, step_id: &str, kind: ConsentKind) -> bool {
        self.consented_steps
            .get(step_id)
            .is_some_and(|kinds| kinds.contains(&kind))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnedWrite {
    pub relative_path: PathBuf,
    pub before_content: Option<Vec<u8>>,
    pub before_digest: Option<[u8; 32]>,
    pub after_digest: [u8; 32],
    pub kind: ManagedKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepReceipt {
    pub step_id: String,
    pub before_digest: Option<[u8; 32]>,
    pub after_digest: Option<[u8; 32]>,
    pub reconciled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRecord {
    pub step_id: String,
    pub status: StepStatus,
    pub before_digest: Option<[u8; 32]>,
    pub after_digest: Option<[u8; 32]>,
    pub owned_writes: Vec<OwnedWrite>,
    pub receipt: Option<StepReceipt>,
    pub executions: u32,
}

impl StepRecord {
    fn pending(step_id: &str) -> Self {
        Self {
            step_id: step_id.to_owned(),
            status: StepStatus::Pending,
            before_digest: None,
            after_digest: None,
            owned_writes: Vec::new(),
            receipt: None,
            executions: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionProgress {
    pub completed: usize,
    pub held: usize,
    pub pending: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackOutcome {
    Reverted {
        relative_path: PathBuf,
    },
    Conflict {
        relative_path: PathBuf,
        expected_digest: [u8; 32],
        actual_digest: Option<[u8; 32]>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackReport {
    pub outcomes: Vec<RollbackOutcome>,
    pub has_conflicts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupSession {
    pub id: String,
    pub os: super::TargetOs,
    pub workspace: PathBuf,
    pub state: SessionState,
    pub steps: Vec<SetupStep>,
    pub records: BTreeMap<String, StepRecord>,
}

impl SetupSession {
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        os: super::TargetOs,
        workspace: impl Into<PathBuf>,
        steps: Vec<SetupStep>,
    ) -> Self {
        let mut records = BTreeMap::new();
        for step in &steps {
            records.insert(step.id().to_owned(), StepRecord::pending(step.id()));
        }
        Self {
            id: id.into(),
            os,
            workspace: workspace.into(),
            state: SessionState::Pending,
            steps,
            records,
        }
    }

    pub fn save_to_journal(&self, journal: &mut impl Durable) -> Result<(), SetupError> {
        journal.record(&[journal::put(format!("setup/session/{}", self.id), self)?])?;
        Ok(())
    }

    pub fn load_from_journal(
        journal: &impl Durable,
        session_id: &str,
    ) -> Result<Option<Self>, SetupError> {
        Ok(journal::read(
            journal,
            &format!("setup/session/{session_id}"),
        )?)
    }

    pub fn mark_in_flight(
        &mut self,
        step_id: &str,
        before_digest: Option<[u8; 32]>,
    ) -> Result<(), SetupError> {
        let record = self
            .records
            .get_mut(step_id)
            .ok_or_else(|| SetupError::UnknownStep(step_id.to_owned()))?;
        record.status = StepStatus::InFlight;
        record.before_digest = before_digest;
        self.state = SessionState::InProgress;
        Ok(())
    }

    pub fn apply_all(
        &mut self,
        grants: &SetupGrants,
        host: &mut impl HostPackageManager,
    ) -> Result<SessionProgress, SetupError> {
        self.state = SessionState::InProgress;
        let ids: Vec<String> = self.steps.iter().map(|s| s.id().to_owned()).collect();
        for step_id in ids {
            let _ = self.apply_step(&step_id, grants, host)?;
        }
        let progress = self.progress();
        self.update_state(progress);
        Ok(progress)
    }

    pub fn resume(
        &mut self,
        grants: &SetupGrants,
        host: &mut impl HostPackageManager,
    ) -> Result<SessionProgress, SetupError> {
        self.state = SessionState::InProgress;
        let ids: Vec<String> = self.steps.iter().map(|s| s.id().to_owned()).collect();
        for step_id in ids {
            let status = self
                .records
                .get(&step_id)
                .map(|r| r.status.clone())
                .ok_or_else(|| SetupError::UnknownStep(step_id.clone()))?;
            match status {
                StepStatus::InFlight => {
                    if !self.try_reconcile_in_flight(&step_id, host)? {
                        let _ = self.apply_step(&step_id, grants, host)?;
                    }
                }
                StepStatus::Pending | StepStatus::Held(_) => {
                    let _ = self.apply_step(&step_id, grants, host)?;
                }
                StepStatus::Completed
                | StepStatus::Failed(_)
                | StepStatus::RolledBack
                | StepStatus::RollbackConflict => {}
            }
        }
        let progress = self.progress();
        self.update_state(progress);
        Ok(progress)
    }

    pub fn apply_step(
        &mut self,
        step_id: &str,
        grants: &SetupGrants,
        host: &mut impl HostPackageManager,
    ) -> Result<StepStatus, SetupError> {
        if self
            .records
            .get(step_id)
            .is_some_and(|r| r.status == StepStatus::Completed)
        {
            return Ok(StepStatus::Completed);
        }

        let step = self
            .steps
            .iter()
            .find(|s| s.id() == step_id)
            .cloned()
            .ok_or_else(|| SetupError::UnknownStep(step_id.to_owned()))?;

        self.execute_step(step, grants, host)
    }

    fn execute_step(
        &mut self,
        step: SetupStep,
        grants: &SetupGrants,
        host: &mut impl HostPackageManager,
    ) -> Result<StepStatus, SetupError> {
        match step {
            SetupStep::LocalTool {
                id,
                name,
                version,
                sha256,
                content,
            } => {
                if !grants.allow_local_workspace {
                    return self.record_hold(
                        &id,
                        HoldReason::PolicyRestricted {
                            detail: "local workspace provisioning is not granted".into(),
                        },
                    );
                }
                let relative = PathBuf::from(format!(".orbist/tools/{name}-{version}"));
                let before_content = read_existing_if_safe(&self.workspace, &relative)?;
                let before_digest = before_content.as_deref().map(sha256_bytes);

                let artifact =
                    provision_local_tool(&self.workspace, &name, &version, sha256, &content)?;
                let owned = OwnedWrite {
                    relative_path: artifact.relative_path,
                    before_content,
                    before_digest,
                    after_digest: artifact.sha256,
                    kind: ManagedKind::ApprovedTool,
                };
                self.record_completed(
                    &id,
                    before_digest,
                    Some(artifact.sha256),
                    Some(owned),
                    false,
                )
            }
            SetupStep::HostPackage { id, name, version } => {
                match provision_host_package(&id, &name, &version, grants, host)? {
                    ProvisionOutcome::Held(reason) => self.record_hold(&id, reason),
                    ProvisionOutcome::Applied => {
                        let after = Some(sha256_bytes(format!("{name}@{version}").as_bytes()));
                        self.record_completed(&id, None, after, None, false)
                    }
                    ProvisionOutcome::AlreadyInstalled => {
                        let after = Some(sha256_bytes(format!("{name}@{version}").as_bytes()));
                        self.record_completed(&id, after, after, None, true)
                    }
                }
            }
            SetupStep::WriteFile {
                id,
                relative_path,
                content,
                executable,
                kind,
            } => {
                if !grants.allow_local_workspace {
                    return self.record_hold(
                        &id,
                        HoldReason::PolicyRestricted {
                            detail: "local workspace writes are not granted".into(),
                        },
                    );
                }
                let before_content = read_existing_if_safe(&self.workspace, &relative_path)?;
                let before_digest = before_content.as_deref().map(sha256_bytes);
                let after_digest = sha256_bytes(&content);
                let _ = write_atomic_in_workspace(
                    &self.workspace,
                    &relative_path,
                    &content,
                    executable,
                )?;
                let owned = OwnedWrite {
                    relative_path,
                    before_content,
                    before_digest,
                    after_digest,
                    kind,
                };
                self.record_completed(&id, before_digest, Some(after_digest), Some(owned), false)
            }
            SetupStep::Destructive { id, .. } => {
                if !grants.has_consent(&id, ConsentKind::Destructive) {
                    return self
                        .record_hold(&id, HoldReason::ConsentRequired(ConsentKind::Destructive));
                }
                self.record_completed(&id, None, None, None, false)
            }
            SetupStep::TrustBoundary { id, .. } => {
                if !grants.has_consent(&id, ConsentKind::NewTrust) {
                    return self
                        .record_hold(&id, HoldReason::ConsentRequired(ConsentKind::NewTrust));
                }
                self.record_completed(&id, None, None, None, false)
            }
        }
    }

    fn try_reconcile_in_flight(
        &mut self,
        step_id: &str,
        host: &impl HostPackageManager,
    ) -> Result<bool, SetupError> {
        let step = self
            .steps
            .iter()
            .find(|s| s.id() == step_id)
            .cloned()
            .ok_or_else(|| SetupError::UnknownStep(step_id.to_owned()))?;

        match step {
            SetupStep::LocalTool {
                id,
                name,
                version,
                sha256,
                ..
            } => {
                let relative = PathBuf::from(format!(".orbist/tools/{name}-{version}"));
                let target = ensure_inside_workspace(&self.workspace, &relative)?;
                if fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_file()) {
                    let current = fs::read(&target)?;
                    if sha256_bytes(&current) == sha256 {
                        let before_digest = self
                            .records
                            .get(&id)
                            .and_then(|record| record.before_digest);
                        let owned = OwnedWrite {
                            relative_path: relative,
                            before_content: None,
                            before_digest,
                            after_digest: sha256,
                            kind: ManagedKind::ApprovedTool,
                        };
                        let _ = self.record_completed(
                            &id,
                            before_digest,
                            Some(sha256),
                            Some(owned),
                            true,
                        )?;
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            SetupStep::WriteFile {
                id,
                relative_path,
                content,
                kind,
                ..
            } => {
                let target = ensure_inside_workspace(&self.workspace, &relative_path)?;
                let expected = sha256_bytes(&content);
                if fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_file()) {
                    let current = fs::read(&target)?;
                    if sha256_bytes(&current) == expected {
                        let before_digest = self
                            .records
                            .get(&id)
                            .and_then(|record| record.before_digest);
                        let owned = OwnedWrite {
                            relative_path,
                            before_content: None,
                            before_digest,
                            after_digest: expected,
                            kind,
                        };
                        let _ = self.record_completed(
                            &id,
                            before_digest,
                            Some(expected),
                            Some(owned),
                            true,
                        )?;
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            SetupStep::HostPackage { id, name, version } => {
                if host.installed(&name).as_deref() == Some(version.as_str()) {
                    let before_digest = self
                        .records
                        .get(&id)
                        .and_then(|record| record.before_digest);
                    let after = Some(sha256_bytes(format!("{name}@{version}").as_bytes()));
                    let _ = self.record_completed(&id, before_digest, after, None, true)?;
                    return Ok(true);
                }
                Ok(false)
            }
            SetupStep::Destructive { .. } | SetupStep::TrustBoundary { .. } => Ok(false),
        }
    }

    pub fn verify_readiness(
        &mut self,
        verifier: &mut impl ReadinessVerifier,
        spec: &ReadinessSpec,
    ) -> ReadinessReport {
        let mut report = evaluate_readiness(&self.workspace, verifier, spec);
        report.ready &= self.progress().completed == self.steps.len();
        if report.ready {
            self.state = SessionState::Ready;
        } else if self.state == SessionState::Ready {
            self.state = SessionState::Failed;
        }
        report
    }

    pub fn rollback(&mut self) -> Result<RollbackReport, SetupError> {
        let mut outcomes = Vec::new();
        let mut has_conflicts = false;

        let step_ids: Vec<String> = self.steps.iter().rev().map(|s| s.id().to_owned()).collect();
        for step_id in step_ids {
            let Some(record) = self.records.get_mut(&step_id) else {
                continue;
            };
            let mut step_conflict = false;
            for owned in record.owned_writes.iter().rev() {
                let target = ensure_inside_workspace(&self.workspace, &owned.relative_path)?;
                let current_bytes = match fs::read(&target) {
                    Ok(bytes) => Some(bytes),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error.into()),
                };
                let actual_digest = current_bytes.as_deref().map(sha256_bytes);

                if actual_digest == Some(owned.after_digest) {
                    match &owned.before_content {
                        Some(prior) => {
                            fs::write(&target, prior)?;
                        }
                        None => {
                            fs::remove_file(&target)?;
                        }
                    }
                    outcomes.push(RollbackOutcome::Reverted {
                        relative_path: owned.relative_path.clone(),
                    });
                } else {
                    has_conflicts = true;
                    step_conflict = true;
                    outcomes.push(RollbackOutcome::Conflict {
                        relative_path: owned.relative_path.clone(),
                        expected_digest: owned.after_digest,
                        actual_digest,
                    });
                }
            }
            if !record.owned_writes.is_empty() {
                record.status = if step_conflict {
                    StepStatus::RollbackConflict
                } else {
                    StepStatus::RolledBack
                };
            }
        }

        self.state = if has_conflicts {
            SessionState::Failed
        } else {
            SessionState::RolledBack
        };

        Ok(RollbackReport {
            outcomes,
            has_conflicts,
        })
    }

    fn record_hold(&mut self, step_id: &str, reason: HoldReason) -> Result<StepStatus, SetupError> {
        let record = self
            .records
            .get_mut(step_id)
            .ok_or_else(|| SetupError::UnknownStep(step_id.to_owned()))?;
        let status = StepStatus::Held(reason);
        record.status = status.clone();
        Ok(status)
    }

    fn record_completed(
        &mut self,
        step_id: &str,
        before_digest: Option<[u8; 32]>,
        after_digest: Option<[u8; 32]>,
        owned: Option<OwnedWrite>,
        reconciled: bool,
    ) -> Result<StepStatus, SetupError> {
        let record = self
            .records
            .get_mut(step_id)
            .ok_or_else(|| SetupError::UnknownStep(step_id.to_owned()))?;
        record.before_digest = before_digest;
        record.after_digest = after_digest;
        if let Some(write) = owned {
            record.owned_writes.push(write);
        }
        if !reconciled {
            record.executions += 1;
        }
        record.receipt = Some(StepReceipt {
            step_id: step_id.to_owned(),
            before_digest,
            after_digest,
            reconciled,
        });
        record.status = StepStatus::Completed;
        Ok(StepStatus::Completed)
    }

    #[must_use]
    pub fn progress(&self) -> SessionProgress {
        let mut progress = SessionProgress {
            completed: 0,
            held: 0,
            pending: 0,
            failed: 0,
        };
        for record in self.records.values() {
            match record.status {
                StepStatus::Completed => progress.completed += 1,
                StepStatus::Held(_) => progress.held += 1,
                StepStatus::Pending | StepStatus::InFlight => progress.pending += 1,
                StepStatus::Failed(_) | StepStatus::RolledBack | StepStatus::RollbackConflict => {
                    progress.failed += 1;
                }
            }
        }
        progress
    }

    fn update_state(&mut self, progress: SessionProgress) {
        if progress.failed > 0 {
            self.state = SessionState::Failed;
        } else if progress.held > 0 {
            self.state = SessionState::Paused;
        } else if progress.pending > 0 {
            self.state = SessionState::InProgress;
        }
    }
}

fn read_existing_if_safe(workspace: &Path, relative: &Path) -> Result<Option<Vec<u8>>, SetupError> {
    let target = ensure_inside_workspace(workspace, relative)?;
    match fs::symlink_metadata(&target) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(SetupError::PathEscape(relative.display().to_string()));
            }
            if metadata.is_file() {
                Ok(Some(fs::read(&target)?))
            } else {
                Ok(None)
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
