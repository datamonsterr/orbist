use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_RETIRE_WAIT_SECS: u64 = 3600;
pub const MAX_RETIRE_WAIT_SECS: u64 = 86_400;

fn default_wait_timeout_secs() -> u64 {
    orbist_trace::skip!(
        "default_wait_timeout_secs is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    DEFAULT_RETIRE_WAIT_SECS
}

fn default_true() -> bool {
    orbist_trace::skip!(
        "default_true is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub reason: &'static str,
    pub message: String,
}

impl Refusal {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        orbist_trace::skip!(
            "Refusal::new only constructs a retirement record value with no transition to record"
        );
        Self {
            reason,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        orbist_trace::skip!(
            "<Refusal as std :: fmt :: Display>::fmt only renders text for display or debug output and changes no state"
        );
        write!(f, "{}: {}", self.reason, self.message)
    }
}

impl std::error::Error for Refusal {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetirementMode {
    #[default]
    WaitForActiveRuns,
    FailIfBusy,
    InterruptAndStop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetirementOptions {
    #[serde(default)]
    pub mode: RetirementMode,
    #[serde(default = "default_wait_timeout_secs")]
    pub wait_timeout_secs: u64,
    #[serde(default = "default_true")]
    pub revoke_trust: bool,
    #[serde(default = "default_true")]
    pub forget_machine: bool,
}

impl Default for RetirementOptions {
    fn default() -> Self {
        orbist_trace::skip!(
            "<RetirementOptions as Default>::default only constructs a retirement record value with no transition to record"
        );
        Self {
            mode: RetirementMode::default(),
            wait_timeout_secs: DEFAULT_RETIRE_WAIT_SECS,
            revoke_trust: true,
            forget_machine: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetirementStage {
    Drain,
    WaitRuns,
    ResolveDependencies,
    RevokeTrust,
    ForgetMachine,
}

impl RetirementStage {
    pub const ALL: [Self; 5] = [
        Self::Drain,
        Self::WaitRuns,
        Self::ResolveDependencies,
        Self::RevokeTrust,
        Self::ForgetMachine,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        orbist_trace::skip!(
            "RetirementStage::as_str is a read-only or arithmetic helper for the retirement record; its caller records any transition"
        );
        match self {
            Self::Drain => "drain",
            Self::WaitRuns => "wait_runs",
            Self::ResolveDependencies => "resolve_dependencies",
            Self::RevokeTrust => "revoke_trust",
            Self::ForgetMachine => "forget_machine",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    Pending,
    Running,
    Waiting,
    Done,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageReceipt {
    pub stage: RetirementStage,
    pub status: StageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetirementState {
    Planned,
    Running,
    Waiting,
    Done,
    Failed,
    Aborted,
}

impl RetirementState {
    #[must_use]
    pub fn is_settled(self) -> bool {
        orbist_trace::skip!(
            "RetirementState::is_settled is a read-only or arithmetic helper for the retirement record; its caller records any transition"
        );
        matches!(
            self,
            Self::Planned | Self::Done | Self::Failed | Self::Aborted
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerKind {
    ActiveRuns,
    UndeliveredReports,
    UniqueEdits,
    AccountLeases,
    Schedules,
    VoterRoles,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetirementBlocker {
    pub kind: BlockerKind,
    pub count: u32,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetirementPreview {
    #[serde(default)]
    pub active_runs: u32,
    #[serde(default)]
    pub undelivered_reports: u32,
    #[serde(default)]
    pub unique_edits: u32,
    #[serde(default)]
    pub account_leases: u32,
    #[serde(default)]
    pub schedules: u32,
    #[serde(default)]
    pub voter_roles: u32,
}

impl RetirementPreview {
    #[must_use]
    pub fn blockers(&self) -> Vec<RetirementBlocker> {
        orbist_trace::skip!(
            "RetirementPreview::blockers is a read-only or arithmetic helper for the retirement record; its caller records any transition"
        );
        let items = [
            (BlockerKind::ActiveRuns, self.active_runs, "active run"),
            (
                BlockerKind::UndeliveredReports,
                self.undelivered_reports,
                "undelivered report",
            ),
            (BlockerKind::UniqueEdits, self.unique_edits, "unique edit"),
            (
                BlockerKind::AccountLeases,
                self.account_leases,
                "account lease",
            ),
            (BlockerKind::Schedules, self.schedules, "schedule"),
            (BlockerKind::VoterRoles, self.voter_roles, "voter role"),
        ];
        items
            .into_iter()
            .filter(|(_, count, _)| *count > 0)
            .map(|(kind, count, label)| {
                let plural = if count == 1 { "" } else { "s" };
                RetirementBlocker {
                    kind,
                    count,
                    summary: format!("{count} {label}{plural} must be resolved before removal."),
                }
            })
            .collect()
    }

    #[must_use]
    pub fn has_blockers(&self) -> bool {
        orbist_trace::skip!(
            "RetirementPreview::has_blockers is a read-only or arithmetic helper for the retirement record; its caller records any transition"
        );
        self.active_runs > 0
            || self.undelivered_reports > 0
            || self.unique_edits > 0
            || self.account_leases > 0
            || self.schedules > 0
            || self.voter_roles > 0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetirementRecord {
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub options: RetirementOptions,
    pub state: RetirementState,
    pub stages: Vec<StageReceipt>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub preview: RetirementPreview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_runs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_deadline_ms: Option<u64>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl RetirementRecord {
    #[must_use]
    pub fn stage(&self, stage: RetirementStage) -> Option<&StageReceipt> {
        orbist_trace::skip!(
            "RetirementRecord::stage is a read-only or arithmetic helper for the retirement record; its caller records any transition"
        );
        self.stages.iter().find(|s| s.stage == stage)
    }

    #[must_use]
    pub fn blockers(&self) -> Vec<RetirementBlocker> {
        orbist_trace::skip!(
            "RetirementRecord::blockers is a read-only or arithmetic helper for the retirement record; its caller records any transition"
        );
        self.preview.blockers()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmergencyRevocationReceipt {
    pub node_id: String,
    pub reason: String,
    pub revoked_at_ms: u64,
    pub immediate: bool,
}

pub fn validate_options(o: &RetirementOptions) -> Result<(), Refusal> {
    orbist_trace::skip!(
        "validate_options is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    if o.wait_timeout_secs > MAX_RETIRE_WAIT_SECS {
        return Err(Refusal::new(
            "invalid_options",
            format!("waitTimeoutSecs is at most {MAX_RETIRE_WAIT_SECS} (24 hours)."),
        ));
    }
    Ok(())
}

fn receipt(stage: RetirementStage, status: StageStatus) -> StageReceipt {
    orbist_trace::skip!(
        "receipt is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    StageReceipt {
        stage,
        status,
        detail: None,
        reason: None,
        attempts: 0,
        started_at_ms: None,
        finished_at_ms: None,
        data: None,
    }
}

#[must_use]
pub fn stage_enabled(o: &RetirementOptions, stage: RetirementStage) -> bool {
    orbist_trace::skip!(
        "stage_enabled is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    match stage {
        RetirementStage::Drain
        | RetirementStage::WaitRuns
        | RetirementStage::ResolveDependencies => true,
        RetirementStage::RevokeTrust => o.revoke_trust,
        RetirementStage::ForgetMachine => o.forget_machine,
    }
}

#[must_use]
pub fn new_record(
    node_id: &str,
    name: Option<String>,
    options: RetirementOptions,
    preview: RetirementPreview,
    dry_run: bool,
    now_ms: u64,
) -> RetirementRecord {
    orbist_trace::skip!(
        "new_record is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    let stages = RetirementStage::ALL
        .iter()
        .map(|&stage| {
            let mut r = receipt(
                stage,
                if stage_enabled(&options, stage) {
                    StageStatus::Pending
                } else {
                    StageStatus::Skipped
                },
            );
            if r.status == StageStatus::Skipped {
                r.detail = Some("Not asked for.".to_owned());
            }
            r
        })
        .collect();
    RetirementRecord {
        node_id: node_id.to_owned(),
        name,
        options,
        state: if dry_run {
            RetirementState::Planned
        } else {
            RetirementState::Running
        },
        stages,
        dry_run,
        active_runs: Some(preview.active_runs),
        preview,
        wait_deadline_ms: None,
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    }
}

#[must_use]
pub fn next_stage(r: &RetirementRecord) -> Option<RetirementStage> {
    orbist_trace::skip!(
        "next_stage is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    r.stages
        .iter()
        .find(|s| !matches!(s.status, StageStatus::Done | StageStatus::Skipped))
        .map(|s| s.stage)
}

#[must_use]
pub fn derive_state(r: &RetirementRecord) -> RetirementState {
    orbist_trace::skip!(
        "derive_state is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    if r.dry_run {
        return RetirementState::Planned;
    }
    if r.state == RetirementState::Aborted {
        return RetirementState::Aborted;
    }
    let has = |st| r.stages.iter().any(|s| s.status == st);
    if has(StageStatus::Failed) {
        RetirementState::Failed
    } else if has(StageStatus::Waiting) {
        RetirementState::Waiting
    } else if next_stage(r).is_none() {
        RetirementState::Done
    } else {
        RetirementState::Running
    }
}

#[derive(Debug, Clone, Default)]
pub struct StageUpdate {
    pub detail: Option<String>,
    pub reason: Option<String>,
    pub data: Option<Value>,
}

impl StageUpdate {
    #[must_use]
    pub fn detail(detail: impl Into<String>) -> Self {
        orbist_trace::skip!(
            "StageUpdate::detail is a read-only or arithmetic helper for the retirement record; its caller records any transition"
        );
        Self {
            detail: Some(detail.into()),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        orbist_trace::skip!(
            "StageUpdate::with_reason only constructs a retirement record value with no transition to record"
        );
        self.reason = Some(reason.into());
        self
    }

    #[must_use]
    pub fn with_data(mut self, data: Value) -> Self {
        orbist_trace::skip!(
            "StageUpdate::with_data only constructs a retirement record value with no transition to record"
        );
        self.data = Some(data);
        self
    }
}

pub fn set_stage(
    r: &mut RetirementRecord,
    stage: RetirementStage,
    status: StageStatus,
    update: StageUpdate,
    now_ms: u64,
) {
    orbist_trace::event!("remote.retire.stage_set", "running": status == StageStatus::Running);
    if let Some(s) = r.stages.iter_mut().find(|s| s.stage == stage) {
        if status == StageStatus::Running && s.status != StageStatus::Running {
            s.attempts = s.attempts.saturating_add(1);
            s.started_at_ms = Some(now_ms);
            s.finished_at_ms = None;
        }
        if matches!(
            status,
            StageStatus::Done | StageStatus::Failed | StageStatus::Skipped
        ) {
            s.finished_at_ms = Some(now_ms);
        }
        s.status = status;
        s.detail = update.detail;
        s.reason = update.reason;
        if update.data.is_some() {
            s.data = update.data;
        }
    }
    r.updated_at_ms = now_ms;
    r.state = derive_state(r);
}

pub fn update_preview(r: &mut RetirementRecord, preview: RetirementPreview, now_ms: u64) {
    orbist_trace::skip!(
        "update_preview is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    r.active_runs = Some(preview.active_runs);
    r.preview = preview;
    r.updated_at_ms = now_ms;
}

pub fn wait_runs(r: &mut RetirementRecord, now_ms: u64) {
    orbist_trace::skip!(
        "wait_runs is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    let runs = r.preview.active_runs;
    let (status, update) = if runs == 0 {
        (
            StageStatus::Done,
            StageUpdate::detail("No active runs remain."),
        )
    } else {
        let deadline = *r.wait_deadline_ms.get_or_insert_with(|| {
            now_ms.saturating_add(r.options.wait_timeout_secs.saturating_mul(1000))
        });
        let (status, reason) = if r.options.mode == RetirementMode::FailIfBusy {
            (StageStatus::Failed, "active_runs_remaining")
        } else if now_ms >= deadline {
            (StageStatus::Failed, "wait_timeout")
        } else {
            (StageStatus::Waiting, "active_runs_remaining")
        };
        let detail =
            format!("{runs} active runs remain. Admission stays paused. Retry after they finish.");
        (status, StageUpdate::detail(detail).with_reason(reason))
    };
    set_stage(r, RetirementStage::WaitRuns, status, update, now_ms);
}

pub fn check_removal_ready(r: &RetirementRecord) -> Result<(), Refusal> {
    orbist_trace::skip!(
        "check_removal_ready is a deterministic or low-level step of the retirement record and its owning caller records the resulting state change"
    );
    let blockers = r.preview.blockers();
    if blockers.is_empty() {
        return Ok(());
    }
    let summary = blockers
        .iter()
        .map(|b| b.summary.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    Err(Refusal::new("blockers_remaining", summary))
}

pub fn resume(
    r: &mut RetirementRecord,
    options: &RetirementOptions,
    now_ms: u64,
) -> Result<(), Refusal> {
    orbist_trace::event!("remote.retire.resume", "options_changed": &r.options != options);
    if &r.options != options {
        return Err(Refusal::new(
            "options_changed",
            "A retirement of this machine is already on record with other options; call again with the same options, or abort it first.",
        ));
    }
    if r.state == RetirementState::Done {
        return Ok(());
    }
    if r.state == RetirementState::Aborted {
        r.state = RetirementState::Running;
    }
    for s in &mut r.stages {
        if s.status == StageStatus::Failed {
            if s.stage == RetirementStage::WaitRuns {
                r.wait_deadline_ms = None;
            }
            s.status = StageStatus::Pending;
        }
    }
    r.updated_at_ms = now_ms;
    r.state = derive_state(r);
    Ok(())
}

pub fn abort(r: &mut RetirementRecord, now_ms: u64) -> Result<Option<RetirementStage>, Refusal> {
    orbist_trace::event!("remote.retire.abort", "already_done": r.state == RetirementState::Done);
    if r.state == RetirementState::Done {
        return Err(Refusal::new(
            "already_done",
            "This machine's retirement already finished; there is nothing to abort.",
        ));
    }
    let started = r
        .stages
        .iter()
        .find(|s| s.status == StageStatus::Running)
        .map(|s| s.stage);
    for s in &mut r.stages {
        if s.status == StageStatus::Waiting {
            s.status = StageStatus::Failed;
            s.reason = Some("aborted".to_owned());
            s.detail = Some("Aborted by operator.".to_owned());
            s.finished_at_ms = Some(now_ms);
        }
    }
    r.state = RetirementState::Aborted;
    r.updated_at_ms = now_ms;
    Ok(started)
}

#[must_use]
pub fn emergency_revoke(
    node_id: &str,
    reason: impl Into<String>,
    now_ms: u64,
) -> EmergencyRevocationReceipt {
    orbist_trace::event!("remote.retire.emergency_revoke", "node": node_id);
    EmergencyRevocationReceipt {
        node_id: node_id.to_owned(),
        reason: reason.into(),
        revoked_at_ms: now_ms,
        immediate: true,
    }
}

#[cfg(test)]
mod tests;
