use super::{
    Action, CloudView, Decision, Id, Path, Reply, Request, Result, SessionView, checked, device,
};
use orbist_engine::{
    desktop::Journal,
    health,
    inventory::host::{HostSource, System},
    setup::{self, SetupSession, SetupStep, TargetOs},
};
use orbist_fleet::{ControlState, Coordinator};
use orbist_protocol::{DeviceControl, NodeKey, cloud::SetupStepView};

const UNKNOWN: &str = "Device information unavailable";
const FAILED: &str = "Cannot update the isolated setup session";

use orbist_protocol::HealthReport;

fn now() -> u64 {
    orbist_trace::skip!("Reads wall clock seconds for machine health");
    crate::view::millis() / 1000
}

fn trace_readings(home: &Coordinator, node: &NodeKey) -> bool {
    use orbist_protocol::control::{SettingKey, SettingValue};
    orbist_trace::skip!("Health admission always runs even when diagnostic logging is quiet");
    orbist_trace::enabled()
        && home.device_settings(node).is_ok_and(|settings| {
            settings.installed.get(&SettingKey::Diagnostics) != Some(&SettingValue::Quiet)
        })
}

pub(in crate::service) fn ingest_remote(
    home: &mut Coordinator,
    node: &NodeKey,
    report: &HealthReport,
) -> Result<()> {
    if trace_readings(home, node) {
        orbist_trace::event!("machine.remote_health", "node": node.0.clone(), "free_mib": report.free_mib);
    }
    let grants: Vec<_> = orbist_engine::desktop::members(home)
        .map_err(|_| UNKNOWN)?
        .into_iter()
        .filter(|member| member.status.role.runs_work())
        .map(|member| member.node)
        .collect();
    let Some(target) = health::Device::authorized(node, &grants) else {
        return Ok(());
    };
    let reading = health::host::Reading {
        free_mib: report.free_mib,
        battery_percent: report.battery_percent,
        celsius: u8::try_from(report.celsius).unwrap_or(u8::MAX),
    };
    let pressure =
        health::host::pressure(reading, report.cores.max(1), report.agents, report.builds);
    let revision = report
        .applied_revision
        .as_deref()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(report.revision);
    let sample = health::Sample {
        boot: report.boot,
        sequence: report.sequence,
        observed: report.observed,
        revision,
        session: None,
        pressure,
    };
    let _ = target
        .receive(&mut Journal(home), sample, now())
        .map_err(|_| UNKNOWN)?;
    drop(
        orbist_engine::desktop::fleet::config::record_worker_revision(
            home,
            node,
            report.applied_revision.as_deref(),
            report.last_verified_ms,
        ),
    );
    Ok(())
}

pub(in crate::service) fn settle_remote_maintenance(
    home: &mut Coordinator,
    node: &NodeKey,
) -> Result<()> {
    orbist_trace::skip!("Settles completed remote maintenance control orders when present");
    let Some(controlled) = home.control(node).map_err(|_| UNKNOWN)? else {
        return Ok(());
    };
    let reclaim = match controlled.order.action {
        DeviceControl::Reclaim { .. } => true,
        DeviceControl::LimitConcurrency { .. } => false,
        _ => return Ok(()),
    };
    let outcome = match controlled.state {
        ControlState::Done => {
            if reclaim {
                parse_reclaim_outcome(controlled.outcome.as_deref())
            } else {
                health::Outcome::Applied
            }
        }
        ControlState::Failed(_) => health::Outcome::Deferred(health::Reason::Unsupported),
        ControlState::Waiting | ControlState::Sent => return Ok(()),
    };
    let grants: Vec<_> = orbist_engine::desktop::members(home)
        .map_err(|_| UNKNOWN)?
        .into_iter()
        .map(|member| member.node)
        .collect();
    if let Some(target) = health::Device::authorized(node, &grants) {
        let _ = target
            .settle_pending(&mut Journal(home), reclaim, outcome, now())
            .map_err(|_| UNKNOWN)?;
    }
    Ok(())
}

fn parse_reclaim_outcome(text: Option<&str>) -> health::Outcome {
    orbist_trace::skip!("Pure parser for remote reclaim control report payload");
    let Some(text) = text else {
        return health::Outcome::Reclaimed {
            bytes: 0,
            failed: 0,
        };
    };
    let mut parts = text.split(':');
    if parts.next() == Some("reclaimed") {
        let bytes = parts
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let failed = parts
            .next()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        return health::Outcome::Reclaimed { bytes, failed };
    }
    health::Outcome::Reclaimed {
        bytes: 0,
        failed: 0,
    }
}

fn node(view: &CloudView, id: Id) -> Result<NodeKey> {
    view.device_names
        .get(&id)
        .cloned()
        .map(NodeKey)
        .ok_or(UNKNOWN)
}

fn authorized<'a>(view: &CloudView, node: &'a NodeKey) -> Result<health::Device<'a>> {
    let grants: Vec<_> = view.device_names.values().cloned().map(NodeKey).collect();
    health::Device::authorized(node, &grants).ok_or(UNKNOWN)
}

pub(super) fn entries(home: &mut Coordinator, view: &CloudView, id: Id) -> Result<Vec<String>> {
    let target = node(view, id)?;
    let history = authorized(view, &target)?
        .history(&Journal(home), now())
        .map_err(|_| UNKNOWN)?;
    let mut entries: Vec<_> = history
        .outcomes
        .iter()
        .map(|r| (r.at, format!("{:?} · {:?}", r.attempt.action, r.outcome)))
        .chain(history.samples.iter().map(|r| {
            (
                r.received,
                format!(
                    "{} MiB free · revision {}",
                    r.sample.pressure.free_mib, r.sample.revision
                ),
            )
        }))
        .collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.0));
    Ok(entries
        .into_iter()
        .map(|(time, entry)| format!("{time} · {entry}"))
        .collect())
}

pub(super) fn refresh(home: &mut Coordinator, view: &mut CloudView) -> Result<()> {
    let local = home.identity().node_key.clone();
    view.device_names.clear();
    view.device_names.insert(Id::default(), local.0.clone());
    for member in orbist_engine::desktop::members(home).map_err(|_| UNKNOWN)? {
        if member.node == local || !member.status.role.runs_work() {
            continue;
        }
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&super::digest(&member.node)?[..8]);
        let id = Id::new(u64::from_be_bytes(bytes) >> 1).map_err(|_| UNKNOWN)?;
        if view.device_names.insert(id, member.node.0).is_some() {
            return Err(UNKNOWN);
        }
    }
    view.health.clear();
    for (&id, name) in &view.device_names {
        let target = NodeKey(name.clone());
        let host = authorized(view, &target)?;
        let mut history = host.history(&Journal(home), now()).map_err(|_| UNKNOWN)?;
        if target != local
            && home
                .status(&target, home.now())
                .is_none_or(|s| s.liveness != orbist_fleet::Liveness::Online)
        {
            if !history.disconnected {
                host.disconnect(&mut Journal(home)).map_err(|_| UNKNOWN)?;
            }
            history.stale = true;
        }
        view.health.push(health::project(id, &history));
    }
    Ok(())
}

fn boot() -> u64 {
    static BOOT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *BOOT.get_or_init(now)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Live {
    pub(super) agents: u32,
    pub(super) builds: u32,
}

pub(super) fn live(home: &mut Coordinator, running_agents: usize) -> Result<Live> {
    orbist_trace::skip!("Reads live machine state");
    let machine = home.identity().device_name.clone();
    let builds = orbist_engine::execution::reservations(&Journal(home))
        .map_err(|_| UNKNOWN)?
        .iter()
        .filter(|held| {
            held.machine == machine && held.kind == orbist_engine::execution::WorkKind::Build
        })
        .count();
    Ok(Live {
        agents: u32::try_from(running_agents).unwrap_or(u32::MAX),
        builds: u32::try_from(builds).unwrap_or(u32::MAX),
    })
}

pub(super) fn ingest(
    home: &mut Coordinator,
    source: &dyn HostSource,
    running_agents: usize,
) -> Result<()> {
    orbist_trace::skip!("trace_health deduplicates repeated machine readings");
    let local = home.identity().node_key.clone();
    let device = health::Device::authorized(&local, std::slice::from_ref(&local)).ok_or(UNKNOWN)?;
    let at = now();
    let Ok(reading) = health::host::read_pressure(host_os(), source) else {
        return Ok(());
    };
    let live = live(home, running_agents)?;
    let cores =
        std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(1));
    let boot = boot();
    let sequence = device
        .history(&Journal(home), at)
        .map_err(|_| UNKNOWN)?
        .samples
        .last()
        .filter(|last| last.sample.boot == boot)
        .map_or(1, |last| last.sample.sequence.saturating_add(1));
    if trace_readings(home, &local) {
        trace_health(source, reading, cores);
    }
    let sample = health::Sample {
        boot,
        sequence,
        observed: at,
        revision: 0,
        session: None,
        pressure: health::host::pressure(reading, cores, live.agents, live.builds),
    };
    device
        .receive(&mut Journal(home), sample, at)
        .map(|_| ())
        .map_err(|_| UNKNOWN)
}

fn trace_health(source: &dyn HostSource, reading: health::host::Reading, cores: u32) {
    type Snapshot = (health::host::Reading, u32, Option<f64>);
    thread_local! {
        static LAST: std::cell::Cell<Option<Snapshot>> = const { std::cell::Cell::new(None) };
    }
    let load = source
        .file("/proc/loadavg")
        .and_then(|value| value.split_whitespace().next()?.parse::<f64>().ok());
    let snapshot = Some((reading, cores, load));
    if LAST.replace(snapshot) != snapshot {
        orbist_trace::event!("machine.health", "free_mib": reading.free_mib, "battery_percent": reading.battery_percent,
            "celsius": (reading.celsius != 0).then_some(reading.celsius), "cores": cores, "load_1m": load);
    }
}

fn host_os() -> TargetOs {
    if cfg!(windows) {
        TargetOs::Windows
    } else if cfg!(target_os = "macos") {
        TargetOs::MacOs
    } else {
        TargetOs::Linux
    }
}

fn host_packages() -> setup::SystemPackages<System> {
    setup::SystemPackages::new(System, host_os())
}

fn verify(
    session: &mut SetupSession,
    request: &orbist_protocol::cloud::SetupRequest,
) -> Result<()> {
    let relative = std::path::PathBuf::from("profile.json");
    let file = setup::ensure_inside_workspace(&session.workspace, &relative).map_err(|_| FAILED)?;
    let expected = serde_json::to_vec(request).map_err(|_| FAILED)?;
    let profile_matches = std::fs::symlink_metadata(&file)
        .is_ok_and(|m| m.is_file() && m.len() == expected.len() as u64)
        && std::fs::read(file).is_ok_and(|bytes| bytes == expected);
    let wanted: Vec<(String, String)> = session
        .steps
        .iter()
        .filter_map(|step| match step {
            SetupStep::HostPackage { name, version, .. } => Some((name.clone(), version.clone())),
            _ => None,
        })
        .collect();
    let versions = host_packages().versions(wanted.iter().map(|(name, _)| name.as_str()));
    let mut verifier = setup::FsReadinessVerifier {
        versions,
        project_check: profile_matches
            .then_some(())
            .ok_or_else(|| "Profile changed".to_owned()),
    };
    let spec = setup::ReadinessSpec {
        required_paths: vec![relative.clone()],
        expected_versions: wanted
            .into_iter()
            .map(|(name, expected_version)| setup::VersionExpectation {
                name,
                expected_version,
            })
            .collect(),
        permission_checks: vec![setup::PermissionExpectation {
            relative_path: relative,
            require_executable: false,
        }],
        project_check_name: "Verify profile".into(),
    };
    session.verify_readiness(&mut verifier, &spec);
    Ok(())
}

fn step_label(id: &str) -> String {
    orbist_trace::skip!("Pure formatter for machine setup step display label");
    match id {
        "profile" => "Write profile settings".into(),
        "target-login" => "Authorize isolated login".into(),
        _ => id.to_owned(),
    }
}

fn step_detail(id: &str, record: &setup::StepRecord) -> SetupStepView {
    orbist_trace::skip!("Pure formatter for setup step view");
    let (status, blocker) = match &record.status {
        setup::StepStatus::Pending => ("Pending".into(), None),
        setup::StepStatus::InFlight => ("Running".into(), None),
        setup::StepStatus::Completed => ("Completed".into(), None),
        setup::StepStatus::Held(setup::HoldReason::ConsentRequired(kind)) => (
            "Waiting for approval".into(),
            Some(format!("Confirm {kind:?} before continuing")),
        ),
        setup::StepStatus::Held(setup::HoldReason::UnsupportedPlatform { os, target }) => (
            "Unsupported".into(),
            Some(format!("Unsupported platform {os:?}: {target}")),
        ),
        setup::StepStatus::Held(setup::HoldReason::PolicyRestricted { detail }) => {
            ("Blocked".into(), Some(detail.clone()))
        }
        setup::StepStatus::Failed(reason) => ("Failed".into(), Some(reason.clone())),
        setup::StepStatus::RolledBack => ("Rolled back".into(), None),
        setup::StepStatus::RollbackConflict => (
            "Kept local edits".into(),
            Some("Local changes outside Orbist were preserved".into()),
        ),
    };
    SetupStepView {
        id: id.to_owned(),
        label: step_label(id),
        status,
        blocker,
    }
}

#[allow(clippy::too_many_lines)]
fn session(
    runtime: &super::Runtime,
    home: &mut Coordinator,
    view: &mut CloudView,
    request: &Request,
    data: &Path,
) -> Result<Reply> {
    orbist_trace::event!("machine.setup_session");
    let (id, setup, mut session) = match request {
        Request::StartSetup(change) => {
            let request = checked(view, change)?;
            device(view, request.device)?;
            let target_node = node(view, request.device)?;
            let local = target_node == home.identity().node_key;
            if request.template != Id::default() {
                return Err("Choose an available template");
            }
            let number = view.revision.saturating_add(1);
            let id = Id::new(number).map_err(|_| FAILED)?;
            let os = if cfg!(windows) {
                TargetOs::Windows
            } else if cfg!(target_os = "macos") {
                TargetOs::MacOs
            } else {
                TargetOs::Linux
            };
            let workspace = data.join(format!("environment-{number}"));
            std::fs::create_dir(&workspace).map_err(|_| FAILED)?;
            let login_target = if local {
                "Local account".into()
            } else {
                let label = home
                    .member_name(&target_node)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&target_node.0);
                format!("Remote computer ({label})")
            };
            let steps = vec![
                SetupStep::WriteFile {
                    id: "profile".into(),
                    relative_path: "profile.json".into(),
                    content: serde_json::to_vec(request).map_err(|_| FAILED)?,
                    executable: false,
                    kind: setup::ManagedKind::AmbiguousDotfile,
                },
                SetupStep::TrustBoundary {
                    id: "target-login".into(),
                    target: login_target,
                },
            ];
            (
                id,
                request.clone(),
                SetupSession::new(number.to_string(), os, workspace, steps),
            )
        }
        Request::ResumeSetup(change) | Request::RollbackSetup(change) => {
            let id = *checked(view, change)?;
            let current = view
                .sessions
                .iter()
                .find(|s| s.id == id)
                .ok_or("Setup session unavailable")?;
            let key = serde_json::to_string(&id).map_err(|_| FAILED)?;
            let session = SetupSession::load_from_journal(&Journal(home), &key)
                .map_err(|_| FAILED)?
                .ok_or(FAILED)?;
            if session.workspace != data.join(format!("environment-{key}"))
                || session.state == setup::SessionState::RolledBack
            {
                return Err(FAILED);
            }
            (id, current.request.clone(), session)
        }
        _ => return Err(FAILED),
    };
    if matches!(request, Request::RollbackSetup(_)) {
        session.rollback().map_err(|_| FAILED)?;
    } else {
        let local = setup::SetupGrants::local_only();
        let grants = runtime.setup_grants.get(&id).unwrap_or(&local);
        session
            .resume(grants, &mut host_packages())
            .map_err(|_| FAILED)?;
        verify(&mut session, &setup)?;
    }
    session
        .save_to_journal(&mut Journal(home))
        .map_err(|_| FAILED)?;
    let step_details: Vec<SetupStepView> = session
        .steps
        .iter()
        .filter_map(|s| {
            session
                .records
                .get(s.id())
                .map(|record| step_detail(s.id(), record))
        })
        .collect();
    let steps = step_details
        .iter()
        .map(|detail| format!("{} · {}", detail.label, detail.status))
        .collect();
    let blocker = step_details
        .iter()
        .find_map(|detail| detail.blocker.clone());
    let state = match session.state {
        setup::SessionState::Pending => "Pending",
        setup::SessionState::InProgress => "In progress",
        setup::SessionState::Paused => "Paused",
        setup::SessionState::Ready => "Ready",
        setup::SessionState::Failed => "Failed",
        setup::SessionState::RolledBack => "Rolled back",
    }
    .to_owned();
    let next_action = match session.state {
        setup::SessionState::Ready => Some("Ready to dispatch work".into()),
        setup::SessionState::RolledBack => Some("Owned setup changes reverted".into()),
        _ if blocker.is_some() => Some("Approve the held step to resume, or roll back".into()),
        _ => Some("Resume machine setup".into()),
    };
    let can_rollback = session.state != setup::SessionState::RolledBack
        && session
            .records
            .values()
            .any(|record| record.status != setup::StepStatus::Pending);
    let summary = SessionView {
        id,
        request: setup,
        steps,
        ready: session.state == setup::SessionState::Ready,
        state,
        step_details,
        blocker,
        next_action,
        can_rollback,
    };
    view.sessions.retain(|s| s.id != id);
    view.sessions.push(summary.clone());
    Ok(Reply::Setup(summary))
}

#[allow(clippy::too_many_lines)]
fn maintain(
    home: &mut Coordinator,
    view: &mut CloudView,
    change: &orbist_protocol::cloud::Change<orbist_protocol::cloud::MaintenanceRequest>,
    data: &Path,
) -> Result<Reply> {
    orbist_trace::event!("machine.maintain", "device": change.value.device.get());
    let request = checked(view, change)?;
    device(view, request.device)?;
    let target = node(view, request.device)?;
    let host = authorized(view, &target)?;
    let action = match request.action {
        Action::Wake | Action::Sleep => return Err("Power controls are unavailable"),
        Action::LimitConcurrency(n) => health::Action::LimitConcurrency(n),
        Action::Reclaim(_) => health::Action::Reclaim,
    };
    let attempt = health::Attempt {
        id: view.revision.saturating_add(1),
        action,
        session: None,
    };
    let at = now();
    let history = host.history(&Journal(home), at).map_err(|_| UNKNOWN)?;
    let local = request.device == Id::default();
    let activity = match history.samples.last() {
        None => health::Activity::Unknown,
        Some(last) if last.sample.pressure.agents + last.sample.pressure.builds > 0 => {
            health::Activity::Busy
        }
        Some(_) => health::Activity::Idle,
    };
    let supports_control = home
        .capabilities(&target)
        .contains(orbist_protocol::DEVICE_CONTROL);
    let outcome = match action {
        _ if !local && !supports_control => {
            Ok(health::Outcome::Deferred(health::Reason::Unsupported))
        }
        health::Action::Reclaim if local => {
            let target = match request.action {
                Action::Reclaim(id) => id.get(),
                _ => return Err(UNKNOWN),
            };
            host.maintain(
                &mut Journal(home),
                attempt,
                at,
                || activity,
                || {
                    let mut cache = health::host::DirCache::new(data.join("cache"));
                    let result = health::reclaim(&mut cache, [target]);
                    health::Outcome::Reclaimed {
                        bytes: result.bytes,
                        failed: result.skipped.len(),
                    }
                },
            )
        }
        health::Action::Reclaim => {
            let reclaim_id = match request.action {
                Action::Reclaim(id) => id.get(),
                _ => return Err(UNKNOWN),
            };
            let order = DeviceControl::Reclaim { target: reclaim_id };
            let outcome = host
                .maintain(
                    &mut Journal(home),
                    attempt,
                    at,
                    || activity,
                    || health::Outcome::Pending,
                )
                .map_err(|_| UNKNOWN)?;
            if outcome == health::Outcome::Pending && home.order_control(&target, order).is_err() {
                drop(host.settle_pending(
                    &mut Journal(home),
                    true,
                    health::Outcome::Deferred(health::Reason::Stale),
                    at,
                ));
                Ok(health::Outcome::Deferred(health::Reason::Stale))
            } else {
                Ok(outcome)
            }
        }
        health::Action::LimitConcurrency(limit) if !local => {
            let order = DeviceControl::LimitConcurrency { limit };
            let outcome = host
                .maintain(
                    &mut Journal(home),
                    attempt,
                    at,
                    || health::Activity::Idle,
                    || health::Outcome::Applied,
                )
                .map_err(|_| UNKNOWN)?;
            if outcome == health::Outcome::Applied && home.order_control(&target, order).is_err() {
                Ok(health::Outcome::Deferred(health::Reason::Stale))
            } else {
                Ok(outcome)
            }
        }
        _ => host.maintain(
            &mut Journal(home),
            attempt,
            at,
            || {
                if matches!(action, health::Action::LimitConcurrency(_)) {
                    health::Activity::Idle
                } else {
                    health::Activity::Unknown
                }
            },
            || health::Outcome::Deferred(health::Reason::Unsupported),
        ),
    }
    .map_err(|_| UNKNOWN)?;
    let (applied, reclaimed, reason) = match outcome {
        health::Outcome::Applied => (true, 0, "Applied".into()),
        health::Outcome::Pending => (false, 0, "Pending remote worker".into()),
        health::Outcome::Reclaimed { bytes, failed } => {
            (failed == 0, bytes, format!("Reclaimed {bytes} B"))
        }
        other => (false, 0, format!("{other:?}")),
    };
    Ok(Reply::Maintenance(Decision {
        applied,
        reason,
        reclaimed,
    }))
}

pub(super) fn change(
    runtime: &super::Runtime,
    home: &mut Coordinator,
    view: &mut CloudView,
    request: &Request,
    data: &Path,
) -> Result<Reply> {
    orbist_trace::skip!("Applies a machine change; the provider layer traces the resulting state");
    match request {
        Request::Maintain(change) => maintain(home, view, change, data),
        _ => session(runtime, home, view, request, data),
    }
}
