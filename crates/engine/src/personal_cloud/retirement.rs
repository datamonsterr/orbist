use std::collections::BTreeSet;

use orbist_cloud::{Custody, Reason as CloudReason, Recipient};
use orbist_fleet::{Coordinator, ReplicaError, Topology};
use orbist_protocol::{NodeKey, Refusal as FleetRefusal};
use orbist_routing::presets::Preset;
use orbist_store::Change;
use serde::Deserialize;

use crate::{
    execution::{Capacity, Context, Lease, Routed},
    journal,
};

pub use orbist_remote::retire::{
    BlockerKind, DEFAULT_RETIRE_WAIT_SECS, EmergencyRevocationReceipt, MAX_RETIRE_WAIT_SECS,
    Refusal as RetirementRefusal, RetirementBlocker, RetirementMode, RetirementOptions,
    RetirementPreview, RetirementRecord, RetirementStage, RetirementState, StageReceipt,
    StageStatus,
};

const RECORD_PREFIX: &str = "retirement/record/";
const FORGOTTEN_PREFIX: &str = "retirement/forgotten/";
const EMERGENCY_PREFIX: &str = "retirement/emergency/";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FleetProfile {
    pub topology: Option<Topology>,
    pub unique_edits: u32,
    pub undelivered_reports: u32,
    pub schedules: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum RetirementError {
    #[error("machine is not enrolled")]
    NotEnrolled,
    #[error("refused: {0}")]
    Refused(#[from] RetirementRefusal),
    #[error("fleet refusal: {0}")]
    Fleet(#[from] FleetRefusal),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[derive(Debug, Deserialize)]
struct StoredSchedule {
    paused: bool,
}

fn record_key(node: &NodeKey) -> String {
    orbist_trace::skip!("Pure journal key formatter for retirement records");
    format!("{RECORD_PREFIX}{}", node.0)
}

fn forgotten_key(node: &NodeKey) -> String {
    orbist_trace::skip!("Pure journal key formatter for forgotten machines");
    format!("{FORGOTTEN_PREFIX}{}", node.0)
}

fn emergency_key(node: &NodeKey) -> String {
    orbist_trace::skip!("Pure journal key formatter for emergency receipts");
    format!("{EMERGENCY_PREFIX}{}", node.0)
}

fn capacity_key(machine: &str) -> String {
    orbist_trace::skip!("Pure journal key formatter for capacity records");
    format!("capacity/{machine}")
}

fn barred_key(device: &str) -> String {
    orbist_trace::skip!("Pure journal key formatter for barred devices");
    format!("barred/{device}")
}

fn matches_node(candidate: &str, node: &NodeKey, member_name: Option<&str>) -> bool {
    orbist_trace::skip!("Pure name comparison");
    candidate == node.0 || member_name.is_some_and(|name| !name.is_empty() && candidate == name)
}

fn count_u32(value: usize) -> u32 {
    orbist_trace::skip!("Pure saturating count conversion");
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn commit(home: &mut Coordinator, changes: &[Change]) -> Result<(), RetirementError> {
    orbist_trace::skip!("Thin commit wrapper; each retirement stage records its own transition");
    if changes.is_empty() {
        return Ok(());
    }
    home.commit_with(None, changes)?;
    Ok(())
}

fn save_record(
    home: &mut Coordinator,
    node: &NodeKey,
    record: &RetirementRecord,
) -> Result<(), RetirementError> {
    orbist_trace::skip!(
        "Persistence helper; the retirement stages record the transition they save"
    );
    let change = journal::put(record_key(node), record)?;
    commit(home, &[change])
}

fn node_names<'a>(node: &'a NodeKey, member_name: Option<&'a str>) -> BTreeSet<&'a str> {
    orbist_trace::skip!("Pure candidate name set");
    let mut names = BTreeSet::new();
    names.insert(node.0.as_str());
    if let Some(name) = member_name
        && !name.is_empty()
    {
        names.insert(name);
    }
    names
}

fn pause_admission_changes(
    home: &Coordinator,
    node: &NodeKey,
    member_name: Option<&str>,
) -> Result<Vec<Change>, RetirementError> {
    orbist_trace::skip!("Pure change builder; the retirement drain stage records the pause");
    let mut changes = Vec::new();
    for name in node_names(node, member_name) {
        let key = capacity_key(name);
        let mut capacity = journal::get::<Capacity>(home, &key)?.unwrap_or_default();
        capacity.preset = Preset::Paused;
        changes.push(journal::put(key, &capacity)?);
    }
    Ok(changes)
}

fn bar_device_changes(
    node: &NodeKey,
    member_name: Option<&str>,
) -> Result<Vec<Change>, RetirementError> {
    orbist_trace::skip!("Pure change builder; the revoke stage records the bar");
    let mut changes = Vec::new();
    for name in node_names(node, member_name) {
        changes.push(journal::put(barred_key(name), &true)?);
    }
    Ok(changes)
}

fn count_active_and_undelivered(
    home: &Coordinator,
    node: &NodeKey,
    member_name: Option<&str>,
) -> Result<(u32, u32), RetirementError> {
    orbist_trace::skip!("Read-only count of active attempts and undelivered reports");
    let mut active_attempts = BTreeSet::new();
    let mut active_tasks = BTreeSet::new();
    let mut undelivered_reports: u32 = 0;

    for (attempt, assignment) in home.assignments() {
        if assignment.node != *node {
            continue;
        }
        if assignment.state.is_final() {
            if assignment
                .execution
                .as_ref()
                .is_some_and(|exec| !exec.parent_notified)
            {
                undelivered_reports = undelivered_reports.saturating_add(1);
            }
        } else {
            active_attempts.insert(format!("{}:{}", attempt.task_id.0, attempt.attempt_id.0));
            active_tasks.insert(attempt.task_id.0.clone());
        }
    }

    if let Some(status) = home.status(node, home.now()) {
        for attempt in status.running {
            active_attempts.insert(format!("{}:{}", attempt.task_id.0, attempt.attempt_id.0));
            active_tasks.insert(attempt.task_id.0);
        }
    }

    let mut extra_reservations: u32 = 0;
    for (key, routed) in journal::entries::<Routed>(home, "reservation/")? {
        if routed.released || !matches_node(&routed.machine, node, member_name) {
            continue;
        }
        if let Some(task) = key.strip_prefix("reservation/")
            && !active_tasks.contains(task)
        {
            extra_reservations = extra_reservations.saturating_add(1);
        }
    }
    let active_runs = count_u32(active_attempts.len()).saturating_add(extra_reservations);
    Ok((active_runs, undelivered_reports))
}

fn count_voter_roles(
    topology: Option<&Topology>,
    node: &NodeKey,
    member_name: Option<&str>,
) -> u32 {
    orbist_trace::skip!("Pure count of voter roles held by a node");
    let Some(topology) = topology else {
        return 0;
    };
    let data = u32::from(
        topology
            .data_voters
            .iter()
            .any(|voter| matches_node(voter, node, member_name)),
    );
    let witness = u32::from(
        topology
            .witness
            .as_deref()
            .is_some_and(|witness| matches_node(witness, node, member_name)),
    );
    data.saturating_add(witness)
}

pub fn preview_retirement(
    home: &Coordinator,
    node: &NodeKey,
    profile: &FleetProfile,
) -> Result<RetirementPreview, RetirementError> {
    orbist_trace::skip!("Read-only preview of what retirement would affect");
    let member_name = home.member_name(node);
    let (active_runs, stored_undelivered) = count_active_and_undelivered(home, node, member_name)?;
    let undelivered_reports = stored_undelivered.saturating_add(profile.undelivered_reports);

    let mut local_edit_contexts: u32 = 0;
    for (key, context) in journal::entries::<Context>(home, "context/")? {
        if !context.local_files {
            continue;
        }
        if let Some((_, machine)) = key.rsplit_once('/')
            && matches_node(machine, node, member_name)
        {
            local_edit_contexts = local_edit_contexts.saturating_add(1);
        }
    }
    let unique_edits = local_edit_contexts.saturating_add(profile.unique_edits);

    let account_leases = count_u32(
        journal::list::<Lease>(home, "lease/")?
            .into_iter()
            .filter(|lease| matches_node(&lease.holder, node, member_name))
            .count(),
    );

    let mut schedules = profile.schedules;
    let is_coordinator = node == &home.identity().node_key
        || member_name.is_some_and(|name| name == home.identity().device_name);
    if is_coordinator && !crate::work::all_paused(home)? {
        let active_schedules = journal::list::<StoredSchedule>(home, "schedule/")?
            .into_iter()
            .filter(|schedule| !schedule.paused)
            .count();
        schedules = schedules.saturating_add(count_u32(active_schedules));
    }

    let voter_roles = count_voter_roles(profile.topology.as_ref(), node, member_name);

    Ok(RetirementPreview {
        active_runs,
        undelivered_reports,
        unique_edits,
        account_leases,
        schedules,
        voter_roles,
    })
}

pub fn retirement_status(
    home: &Coordinator,
    node: &NodeKey,
) -> Result<Option<RetirementRecord>, RetirementError> {
    orbist_trace::skip!("Read-only retirement record lookup");
    Ok(journal::get(home, &record_key(node))?)
}

pub fn list_retirements(home: &Coordinator) -> Result<Vec<RetirementRecord>, RetirementError> {
    orbist_trace::skip!("Read-only retirement record listing");
    Ok(journal::list(home, RECORD_PREFIX)?)
}

pub fn is_machine_forgotten(home: &Coordinator, node: &NodeKey) -> Result<bool, RetirementError> {
    orbist_trace::skip!("Read-only forgotten machine check");
    Ok(journal::get(home, &forgotten_key(node))?.unwrap_or(false))
}

pub fn emergency_revoke_receipt(
    home: &Coordinator,
    node: &NodeKey,
) -> Result<Option<EmergencyRevocationReceipt>, RetirementError> {
    orbist_trace::skip!("Read-only emergency receipt lookup");
    Ok(journal::get(home, &emergency_key(node))?)
}

pub fn retire_machine(
    home: &mut Coordinator,
    node: &NodeKey,
    options: RetirementOptions,
    profile: &FleetProfile,
    dry_run: bool,
    now_ms: u64,
) -> Result<RetirementRecord, RetirementError> {
    orbist_trace::event!("retirement.started", "node": node.0.to_string(), "dry_run": dry_run);
    orbist_remote::retire::validate_options(&options)?;

    let existing = retirement_status(home, node)?;
    let member_name = home.member_name(node).map(str::to_owned);
    if existing.is_none() && home.status(node, home.now()).is_none() {
        return Err(RetirementError::NotEnrolled);
    }

    let preview = preview_retirement(home, node, profile)?;
    if dry_run {
        return Ok(orbist_remote::retire::new_record(
            &node.0,
            member_name,
            options,
            preview,
            true,
            now_ms,
        ));
    }

    let mut record = match existing {
        Some(mut stored) => {
            orbist_remote::retire::resume(&mut stored, &options, now_ms)?;
            if stored.state == RetirementState::Done {
                return Ok(stored);
            }
            orbist_remote::retire::update_preview(&mut stored, preview, now_ms);
            stored
        }
        None => {
            orbist_remote::retire::new_record(&node.0, member_name, options, preview, false, now_ms)
        }
    };
    save_record(home, node, &record)?;

    while let Some(stage) = orbist_remote::retire::next_stage(&record) {
        if !run_stage(home, node, &mut record, stage, profile, now_ms)? {
            break;
        }
    }

    Ok(record)
}

fn run_stage(
    home: &mut Coordinator,
    node: &NodeKey,
    record: &mut RetirementRecord,
    stage: RetirementStage,
    profile: &FleetProfile,
    now_ms: u64,
) -> Result<bool, RetirementError> {
    orbist_trace::event!("retirement.stage_run", "node": node.0.to_string());
    match stage {
        RetirementStage::Drain => run_drain(home, node, record, now_ms),
        RetirementStage::WaitRuns => run_wait_runs(home, node, record, profile, now_ms),
        RetirementStage::ResolveDependencies => {
            run_resolve_dependencies(home, node, record, profile, now_ms)
        }
        RetirementStage::RevokeTrust => run_revoke_trust(home, node, record, now_ms),
        RetirementStage::ForgetMachine => run_forget_machine(home, node, record, now_ms),
    }
}

fn run_drain(
    home: &mut Coordinator,
    node: &NodeKey,
    record: &mut RetirementRecord,
    now_ms: u64,
) -> Result<bool, RetirementError> {
    orbist_trace::event!("retirement.drain_run", "node": node.0.to_string());
    let member_name = home.member_name(node).map(str::to_owned);
    orbist_remote::retire::set_stage(
        record,
        RetirementStage::Drain,
        StageStatus::Running,
        orbist_remote::retire::StageUpdate::default(),
        now_ms,
    );
    save_record(home, node, record)?;

    let changes = pause_admission_changes(home, node, member_name.as_deref())?;
    commit(home, &changes)?;

    orbist_remote::retire::set_stage(
        record,
        RetirementStage::Drain,
        StageStatus::Done,
        orbist_remote::retire::StageUpdate::detail("Admission paused for this machine."),
        now_ms,
    );
    save_record(home, node, record)?;
    Ok(true)
}

fn run_wait_runs(
    home: &mut Coordinator,
    node: &NodeKey,
    record: &mut RetirementRecord,
    profile: &FleetProfile,
    now_ms: u64,
) -> Result<bool, RetirementError> {
    orbist_trace::event!("retirement.wait_runs_checked", "node": node.0.to_string());
    let preview = preview_retirement(home, node, profile)?;
    orbist_remote::retire::update_preview(record, preview, now_ms);
    orbist_remote::retire::wait_runs(record, now_ms);
    save_record(home, node, record)?;
    Ok(record.stage(RetirementStage::WaitRuns).map(|s| s.status) == Some(StageStatus::Done))
}

fn run_resolve_dependencies(
    home: &mut Coordinator,
    node: &NodeKey,
    record: &mut RetirementRecord,
    profile: &FleetProfile,
    now_ms: u64,
) -> Result<bool, RetirementError> {
    orbist_trace::event!("retirement.dependencies_checked", "node": node.0.to_string());
    let preview = preview_retirement(home, node, profile)?;
    orbist_remote::retire::update_preview(record, preview, now_ms);
    match orbist_remote::retire::check_removal_ready(record) {
        Ok(()) => {
            orbist_remote::retire::set_stage(
                record,
                RetirementStage::ResolveDependencies,
                StageStatus::Done,
                orbist_remote::retire::StageUpdate::detail("All retirement blockers resolved."),
                now_ms,
            );
            save_record(home, node, record)?;
            Ok(true)
        }
        Err(refusal) => {
            orbist_remote::retire::set_stage(
                record,
                RetirementStage::ResolveDependencies,
                StageStatus::Waiting,
                orbist_remote::retire::StageUpdate::detail(refusal.message)
                    .with_reason(refusal.reason),
                now_ms,
            );
            save_record(home, node, record)?;
            Ok(false)
        }
    }
}

fn run_revoke_trust(
    home: &mut Coordinator,
    node: &NodeKey,
    record: &mut RetirementRecord,
    now_ms: u64,
) -> Result<bool, RetirementError> {
    orbist_trace::event!("retirement.trust_revocation_run", "node": node.0.to_string());
    let member_name = home.member_name(node).map(str::to_owned);
    orbist_remote::retire::set_stage(
        record,
        RetirementStage::RevokeTrust,
        StageStatus::Running,
        orbist_remote::retire::StageUpdate::default(),
        now_ms,
    );
    save_record(home, node, record)?;

    home.revoke(node)?;
    let changes = bar_device_changes(node, member_name.as_deref())?;
    commit(home, &changes)?;

    orbist_remote::retire::set_stage(
        record,
        RetirementStage::RevokeTrust,
        StageStatus::Done,
        orbist_remote::retire::StageUpdate::detail(
            "Device trust revoked and account leases barred.",
        ),
        now_ms,
    );
    save_record(home, node, record)?;
    Ok(true)
}

fn run_forget_machine(
    home: &mut Coordinator,
    node: &NodeKey,
    record: &mut RetirementRecord,
    now_ms: u64,
) -> Result<bool, RetirementError> {
    orbist_trace::event!("retirement.forget_machine_run", "node": node.0.to_string());
    orbist_remote::retire::set_stage(
        record,
        RetirementStage::ForgetMachine,
        StageStatus::Running,
        orbist_remote::retire::StageUpdate::default(),
        now_ms,
    );
    save_record(home, node, record)?;

    let change = journal::put(forgotten_key(node), &true)?;
    commit(home, &[change])?;

    orbist_remote::retire::set_stage(
        record,
        RetirementStage::ForgetMachine,
        StageStatus::Done,
        orbist_remote::retire::StageUpdate::detail(
            "Machine forgotten from active fleet; host files were not wiped or powered off.",
        ),
        now_ms,
    );
    save_record(home, node, record)?;
    Ok(true)
}

pub fn abort_retirement(
    home: &mut Coordinator,
    node: &NodeKey,
    now_ms: u64,
) -> Result<RetirementRecord, RetirementError> {
    orbist_trace::event!("retirement.aborted", "node": node.0.to_string());
    let mut record = retirement_status(home, node)?.ok_or(RetirementError::NotEnrolled)?;
    let _ = orbist_remote::retire::abort(&mut record, now_ms)?;
    save_record(home, node, &record)?;
    Ok(record)
}

pub fn emergency_revoke_machine(
    home: &mut Coordinator,
    node: &NodeKey,
    reason: impl Into<String>,
    now_ms: u64,
) -> Result<EmergencyRevocationReceipt, RetirementError> {
    orbist_trace::event!("revocation.emergency", "node": node.0.to_string());
    if home.status(node, home.now()).is_none() {
        return Err(RetirementError::NotEnrolled);
    }
    let member_name = home.member_name(node).map(str::to_owned);

    home.revoke(node)?;

    let mut changes = pause_admission_changes(home, node, member_name.as_deref())?;
    changes.extend(bar_device_changes(node, member_name.as_deref())?);

    let receipt = if let Some(existing) = emergency_revoke_receipt(home, node)? {
        existing
    } else {
        let receipt = orbist_remote::retire::emergency_revoke(&node.0, reason, now_ms);
        changes.push(journal::put(emergency_key(node), &receipt)?);
        receipt
    };
    commit(home, &changes)?;
    Ok(receipt)
}

pub fn revoke_cloud_device(custody: &mut Custody, recipient: Recipient) -> Result<(), CloudReason> {
    orbist_trace::skip!(
        "Custody revocation of a recipient key; key material and recipients are not traced"
    );
    custody.revoke(recipient)
}
