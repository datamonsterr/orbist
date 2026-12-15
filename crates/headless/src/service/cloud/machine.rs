use super::{
    Action, CloudView, Decision, HealthView, Id, Path, PowerChange, Reply, Request, Result,
    SessionView, checked, device,
};
use orbist_engine::{
    desktop::Journal,
    health,
    inventory::host::System,
    setup::{self, SetupSession, SetupStep, TargetOs},
};
use orbist_fleet::Coordinator;

const UNKNOWN: &str = "Device information unavailable";
const FAILED: &str = "Cannot update the isolated setup session";

fn now() -> u64 {
    crate::view::millis() / 1000
}

use orbist_protocol::NodeKey;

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
        let mut history = authorized(view, &target)?
            .history(&Journal(home), now())
            .map_err(|_| UNKNOWN)?;
        if target != local
            && home
                .status(&target, home.now())
                .is_none_or(|s| s.liveness != orbist_fleet::Liveness::Online)
        {
            history.stale = true;
        }
        view.health.push(project(id, &history));
    }
    Ok(())
}

fn project(device: Id, history: &health::History) -> HealthView {
    let (start_hour, end_hour) = history.power.hours.unwrap_or_default();
    let mut host = HealthView {
        device,
        last_contact: history.last_contact(),
        stale: history.stale,
        power: "Unknown".into(),
        recommendation: history.recommendation().map_or_else(
            || "No adjustment recommended".to_owned(),
            |reason| format!("{reason:?}"),
        ),
        policy: PowerChange {
            device,
            wake: history.power.wake,
            sleep: history.power.sleep,
            start_hour,
            end_hour,
        },
        ..HealthView::default()
    };
    if let Some(last) = history.samples.last() {
        let p = last.sample.pressure;
        host.free_memory = Some(p.free_mib);
        host.power = p.battery_percent.map_or_else(
            || "External power".to_owned(),
            |pct| format!("{pct}% battery"),
        );
        let limit = history.ceiling.unwrap_or(u32::MAX);
        host.agent_slots = p.agent_limit.min(limit).saturating_sub(p.agents);
        host.build_slots = p.build_limit.min(limit).saturating_sub(p.builds);
    }
    host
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

fn session(
    runtime: &super::Runtime,
    home: &mut Coordinator,
    view: &mut CloudView,
    request: &Request,
    data: &Path,
) -> Result<Reply> {
    let (id, setup, mut session) = match request {
        Request::StartSetup(change) => {
            let request = checked(view, change)?;
            device(view, request.device)?;
            if request.device != Id::default() {
                return Err("Open setup on the target computer");
            }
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
                    target: "Local account".into(),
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
    let steps = session
        .steps
        .iter()
        .filter_map(|s| session.records.get(s.id()))
        .map(|step| format!("{} · {:?}", step.step_id, step.status))
        .collect();
    let summary = SessionView {
        id,
        request: setup,
        steps,
        ready: session.state == setup::SessionState::Ready,
    };
    view.sessions.retain(|s| s.id != id);
    view.sessions.push(summary.clone());
    Ok(Reply::Setup(summary))
}

pub(super) fn change(
    runtime: &super::Runtime,
    home: &mut Coordinator,
    view: &mut CloudView,
    request: &Request,
    data: &Path,
) -> Result<Reply> {
    match request {
        Request::SetPower(change) => {
            let power = checked(view, change)?;
            device(view, power.device)?;
            let hours = (power.wake || power.sleep || power.start_hour != power.end_hour)
                .then_some((power.start_hour, power.end_hour));
            let target = node(view, power.device)?;
            let host = authorized(view, &target)?;
            let expected = host
                .history(&Journal(home), now())
                .map_err(|_| UNKNOWN)?
                .power_revision;
            if !host
                .set_power(
                    &mut Journal(home),
                    expected,
                    health::Power {
                        wake: power.wake,
                        sleep: power.sleep,
                        hours,
                    },
                )
                .map_err(|_| UNKNOWN)?
            {
                return Err("Check the device and local time window");
            }
            refresh(home, view)?;
            Ok(Reply::Health(device(view, power.device)?.clone()))
        }
        Request::Maintain(change) => {
            let request = checked(view, change)?;
            device(view, request.device)?;
            let target = node(view, request.device)?;
            let host = authorized(view, &target)?;
            let action = match request.action {
                Action::Wake => health::Action::Wake,
                Action::Sleep => health::Action::Sleep,
                Action::LimitConcurrency(n) => health::Action::LimitConcurrency(n),
                Action::Reclaim(_) => health::Action::Reclaim,
            };
            let attempt = health::Attempt {
                id: view.revision.saturating_add(1),
                action,
                session: None,
            };
            let outcome = host
                .maintain(
                    &mut Journal(home),
                    attempt,
                    now(),
                    || {
                        if matches!(action, health::Action::LimitConcurrency(_)) {
                            health::Activity::Idle
                        } else {
                            health::Activity::Unknown
                        }
                    },
                    || health::Outcome::Deferred(health::Reason::Unsupported),
                )
                .map_err(|_| UNKNOWN)?;
            Ok(Reply::Maintenance(Decision {
                applied: outcome == health::Outcome::Applied,
                reason: format!("{outcome:?}"),
                reclaimed: 0,
            }))
        }
        _ => session(runtime, home, view, request, data),
    }
}
