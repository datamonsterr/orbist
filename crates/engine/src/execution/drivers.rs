use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{DriverReport, PeerIdentity};
use orbist_remote::drivers::version_cache::SyncVersionCache;
pub use orbist_remote::drivers::{AppliedRuntime, ExecutionLocation, RuntimeStamp, Workspace};
use serde::{Deserialize, Serialize};

use super::{
    Harness, NativeLaunch, Offer, Programs,
    native::Driver,
    routing::{Doubt, identified},
};
use crate::journal;

static VERSION_CACHE: SyncVersionCache<String> = SyncVersionCache::empty();

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub harness: Harness,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptStampRequest {
    pub config_revision: u64,
    pub harness: Harness,
    pub instance_id: String,
    pub display_name: Option<String>,
    pub cli_version: Option<String>,
    pub model: String,
    pub model_options: serde_json::Map<String, serde_json::Value>,
    pub environment_id: String,
    pub machine_label: Option<String>,
    pub execution_location: ExecutionLocation,
    pub runtime_mode: String,
    pub workspace: Option<Workspace>,
    pub thread_id: String,
    pub native_session_ref: Option<String>,
    pub stamped_at: String,
}

#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    #[error("untrusted machine")]
    Distrusted(Doubt),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[must_use]
pub fn driver_command(harness: Harness) -> Option<(&'static str, &'static [&'static str])> {
    match harness {
        Harness::Codex => Some(("codex", &["app-server"])),
        Harness::Claude => Some(("claude", &[])),
        Harness::Antigravity => Some(("agy", &["acp"])),
        Harness::Pi => Some(("pi", &[])),
        Harness::Cursor | Harness::Grok => None,
    }
}

fn harness_driver_id(harness: Harness) -> &'static str {
    orbist_trace::skip!("Pure harness to driver id mapping");
    match harness {
        Harness::Codex => "codex",
        Harness::Claude => "claude",
        Harness::Antigravity => "antigravity",
        Harness::Pi => "pi",
        Harness::Cursor => "cursor",
        Harness::Grok => "grok",
    }
}

#[must_use]
pub fn driver_name(harness: Harness) -> Option<String> {
    driver_command(harness).map(|(program, arguments)| {
        std::iter::once(program)
            .chain(arguments.iter().copied())
            .collect::<Vec<_>>()
            .join(" ")
    })
}

#[must_use]
pub fn normalize_cli_version(version: &str) -> Option<String> {
    orbist_trace::skip!("Pure CLI version normalization");
    let trimmed = version.trim();
    (!trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unknown")).then(|| trimmed.to_owned())
}

#[must_use]
pub fn probe_harness_version(programs: &Programs, harness: Harness) -> Option<String> {
    orbist_trace::skip!(
        "Cached version probe that is polled frequently; discover consumers record installs"
    );
    let (program, _) = driver_command(harness)?;
    let path = programs.resolve(program)?;
    VERSION_CACHE
        .probe(
            || Some(path.clone()),
            (harness_driver_id(harness), program),
            (),
            || version_of(&path, programs).ok_or(()),
        )
        .ok()
}

#[must_use]
pub fn discover(programs: &Programs) -> Vec<Installed> {
    orbist_trace::skip!("Read-only harness discovery from the cached probe");
    Harness::ALL
        .into_iter()
        .filter_map(|harness| {
            let version = probe_harness_version(programs, harness)?;
            Some(Installed { harness, version })
        })
        .collect()
}

#[must_use]
pub fn capture_attempt_stamp(
    programs: &Programs,
    request: AttemptStampRequest,
    account: Option<&str>,
) -> RuntimeStamp {
    orbist_trace::skip!(
        "Pure stamp assembly from the request and cached probe; record_attempt_stamp records the stored stamp"
    );
    let cli_version = request
        .cli_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| probe_harness_version(programs, request.harness));
    let driver = harness_driver_id(request.harness).to_owned();
    let display_name = request
        .display_name
        .or_else(|| driver_name(request.harness));
    RuntimeStamp::capture(
        AppliedRuntime {
            config_revision: request.config_revision,
            driver,
            instance_id: request.instance_id,
            display_name,
            cli_version,
            model: request.model,
            model_options: request.model_options,
            environment_id: request.environment_id,
            machine_label: request.machine_label,
            execution_location: request.execution_location,
            runtime_mode: request.runtime_mode,
            workspace: request.workspace,
        },
        account,
        request.thread_id,
        request.native_session_ref,
        request.stamped_at,
    )
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_POLL: Duration = Duration::from_millis(20);
const PROBE_MAX_BYTES: u64 = 4096;

fn version_of(program: &Path, programs: &Programs) -> Option<String> {
    orbist_trace::skip!(
        "Version probe spawned for the cache; only the cached result matters and it is polled frequently"
    );
    let mut command = Command::new(program);
    NativeLaunch::apply_base_env(&mut command, false);
    if let Some(path) = programs.launch_path() {
        command.env("PATH", path);
    }
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut driver = Driver::spawn(command).ok()?;
    let stdout = probe_pipe(driver.0.stdout().take()?)?;
    let stderr = probe_pipe(driver.0.stderr().take()?)?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    loop {
        match driver.success().ok()? {
            Some(true) => break,
            None if Instant::now() < deadline => thread::sleep(PROBE_POLL),
            _ => return None,
        }
    }
    drop(driver);
    let deadline = Instant::now() + PROBE_POLL * 10;
    [stdout, stderr].into_iter().find_map(|pipe| {
        pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()
    })
}

fn probe_pipe(pipe: impl Read + Send + 'static) -> Option<mpsc::Receiver<String>> {
    orbist_trace::skip!("Bounded probe output may contain sensitive CLI diagnostics");
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            let mut buffer = String::new();
            if let Ok(size) = pipe.take(PROBE_MAX_BYTES + 1).read_to_string(&mut buffer)
                && size as u64 <= PROBE_MAX_BYTES
                && let Some((complete, _)) = buffer.rsplit_once('\n')
                && let Some(line) = complete
                    .lines()
                    .map(str::trim)
                    .find(|line| version_line(line))
            {
                let _sent = tx.send(line.to_owned());
            }
        })
        .ok()?;
    Some(rx)
}

fn version_line(line: &str) -> bool {
    orbist_trace::skip!("Pure recognition of CLI version banners");
    if line == "codex" {
        return true;
    }
    let line = line.strip_suffix(" (Claude Code)").unwrap_or(line);
    let version = match line.split_once(' ') {
        Some(("codex-cli" | "codex" | "claude" | "agy" | "pi" | "Pi" | "Antigravity", value)) => {
            value
        }
        Some(_) => return false,
        None => line,
    };
    let version = version.strip_prefix('v').unwrap_or(version);
    let core = version.split(['-', '+']).next().unwrap_or_default();
    (core.contains('.') || line != version)
        && core
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
        && version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
}

const DRIVERS: &str = "drivers/";
const ATTEMPT_STAMPS: &str = "attempt_stamps/";

fn key(machine: &str) -> String {
    format!("{DRIVERS}{machine}")
}

fn stamp_key(attempt_id: &str) -> String {
    orbist_trace::skip!("Pure journal key formatter for attempt stamps");
    format!("{ATTEMPT_STAMPS}{attempt_id}")
}

pub fn record_attempt_stamp(
    journal: &mut impl Durable,
    attempt_id: &str,
    stamp: &RuntimeStamp,
) -> Result<bool, ReplicaError> {
    orbist_trace::event!("attempt.stamp_recorded", "attempt": attempt_id);
    if attempt_id.trim().is_empty() {
        return Ok(false);
    }
    let key = stamp_key(attempt_id);
    if journal::read::<RuntimeStamp>(journal, &key)?.is_some() {
        return Ok(false);
    }
    journal.record(&[journal::put(key, stamp)?])?;
    Ok(true)
}

pub fn attempt_stamp(
    journal: &impl Durable,
    attempt_id: &str,
) -> Result<Option<RuntimeStamp>, ReplicaError> {
    orbist_trace::skip!("Read-only lookup of a stored attempt stamp");
    if attempt_id.trim().is_empty() {
        return Ok(None);
    }
    journal::read(journal, &stamp_key(attempt_id))
}

#[must_use]
pub fn reports(found: &[Installed]) -> Vec<DriverReport> {
    found
        .iter()
        .filter_map(|installed| {
            let (command, _) = driver_command(installed.harness)?;
            Some(DriverReport {
                command: command.to_owned(),
                version: installed.version.clone(),
            })
        })
        .collect()
}

fn known(report: &DriverReport) -> Option<Installed> {
    let harness = Harness::ALL.into_iter().find(|harness| {
        driver_command(*harness).is_some_and(|(command, _)| command == report.command)
    })?;
    Some(Installed {
        harness,
        version: report.version.clone(),
    })
}

pub fn record_reported(home: &mut Coordinator) -> Result<(), ReplicaError> {
    let reported: Vec<(PeerIdentity, Vec<Installed>)> = home
        .driver_reports()
        .map(|(peer, reports)| (peer.clone(), reports.iter().filter_map(known).collect()))
        .collect();
    for (peer, found) in reported {
        let machine = key(&peer.device_name);
        let held: Option<Vec<Installed>> = journal::get(home, &machine)?;
        if identified(home, &peer).is_ok() && held.as_ref() != Some(&found) {
            let change = journal::put(machine, &found)?;
            home.commit_with(None, &[change])
                .map_err(|_| ReplicaError::Unreplicated)?;
        }
    }
    Ok(())
}

pub fn discoveries(home: &Coordinator) -> Result<Vec<(String, Vec<Installed>)>, ReplicaError> {
    Ok(journal::entries::<Vec<Installed>>(home, DRIVERS)?
        .into_iter()
        .map(|(key, found)| (key[DRIVERS.len()..].to_owned(), found))
        .collect())
}

pub fn record_discovery(
    journal: &mut impl Durable,
    home: &Coordinator,
    peer: &PeerIdentity,
    machine: &str,
    found: &[Installed],
) -> Result<(), DiscoveryError> {
    identified(home, peer).map_err(DiscoveryError::Distrusted)?;
    journal.record(&[journal::put(key(machine), &found)?])?;
    Ok(())
}

pub fn discovered(journal: &impl Durable, machine: &str) -> Result<Vec<Installed>, ReplicaError> {
    Ok(journal::read(journal, &key(machine))?.unwrap_or_default())
}

#[must_use]
pub fn native_offer(found: &[Installed], harness: Harness, peer: &PeerIdentity) -> Option<Offer> {
    found
        .iter()
        .any(|installed| installed.harness == harness)
        .then(|| Offer {
            binds_selection: true,
            peer: peer.clone(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbist_store::Store;
    use serde_json::json;

    #[cfg(unix)]
    #[test]
    fn capture_attempt_stamp_probes_masks_and_persists_immutably()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;

        let bin = tempfile::tempdir()?;
        let codex = bin.path().join("codex");
        std::fs::write(&codex, "#!/bin/sh\necho codex-cli 0.142.0\n")?;
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755))?;
        let programs = Programs::confined(bin.path(), bin.path());

        let stamp = capture_attempt_stamp(
            &programs,
            AttemptStampRequest {
                config_revision: 11,
                harness: Harness::Codex,
                instance_id: "inst-1".into(),
                display_name: None,
                cli_version: None,
                model: "gpt-6.1-sol".into(),
                model_options: [("effort".into(), json!("high"))].into_iter().collect(),
                environment_id: "worker-b".into(),
                machine_label: Some("Builder B".into()),
                execution_location: ExecutionLocation::Local,
                runtime_mode: "approval-required".into(),
                workspace: Some(Workspace {
                    repo: Some("orbist".into()),
                    branch: Some("main".into()),
                    worktree_path: Some("/repo".into()),
                }),
                thread_id: "thread-42".into(),
                native_session_ref: Some("sess-9".into()),
                stamped_at: "2026-12-16T00:00:00Z".into(),
            },
            Some("owner@example.com"),
        );
        assert_eq!(
            stamp.applied().cli_version.as_deref(),
            Some("codex-cli 0.142.0")
        );
        assert_eq!(stamp.applied().config_revision, 11);
        assert_eq!(stamp.applied().model_options["effort"], json!("high"));
        assert_eq!(stamp.stamped_at(), "2026-12-16T00:00:00Z");
        let encoded = serde_json::to_string(&stamp)?;
        assert!(!encoded.contains("owner@example.com"));
        assert!(stamp.auth_label().is_some());

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("orbist.redb");
        {
            let mut journal = Store::open(&path)?;
            assert!(record_attempt_stamp(&mut journal, "attempt-1", &stamp)?);
            assert!(!record_attempt_stamp(&mut journal, " ", &stamp)?);
        }

        std::fs::write(&codex, "#!/bin/sh\necho codex-cli 0.143.0\n")?;
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755))?;
        let upgraded = capture_attempt_stamp(
            &programs,
            AttemptStampRequest {
                config_revision: 12,
                harness: Harness::Codex,
                instance_id: "inst-1".into(),
                display_name: None,
                cli_version: None,
                model: "gpt-6.1-sol".into(),
                model_options: serde_json::Map::new(),
                environment_id: "worker-b".into(),
                machine_label: Some("Renamed B".into()),
                execution_location: ExecutionLocation::Local,
                runtime_mode: "approval-required".into(),
                workspace: None,
                thread_id: "thread-42".into(),
                native_session_ref: None,
                stamped_at: "2026-12-16T01:00:00Z".into(),
            },
            Some("other@example.com"),
        );
        assert_eq!(
            upgraded.applied().cli_version.as_deref(),
            Some("codex-cli 0.143.0")
        );

        let mut reopened = Store::open(&path)?;
        assert!(!record_attempt_stamp(
            &mut reopened,
            "attempt-1",
            &upgraded
        )?);
        assert_eq!(attempt_stamp(&reopened, "attempt-1")?, Some(stamp));
        assert_eq!(attempt_stamp(&reopened, " ")?, None);
        Ok(())
    }

    #[test]
    fn missing_driver_marks_cli_version_unknown() {
        let stamp = capture_attempt_stamp(
            &Programs::none(),
            AttemptStampRequest {
                config_revision: 1,
                harness: Harness::Claude,
                instance_id: "inst-2".into(),
                display_name: None,
                cli_version: Some("  ".into()),
                model: "claude-opus".into(),
                model_options: serde_json::Map::new(),
                environment_id: "worker-c".into(),
                machine_label: None,
                execution_location: ExecutionLocation::Local,
                runtime_mode: "workspace-write".into(),
                workspace: None,
                thread_id: "thread-2".into(),
                native_session_ref: None,
                stamped_at: "2026-12-16T00:00:00Z".into(),
            },
            None,
        );
        assert_eq!(stamp.applied().cli_version, None);
        assert_eq!(
            stamp.format_runtime_short(),
            "claude version unknown · claude-opus"
        );
    }
}
