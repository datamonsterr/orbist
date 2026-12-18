use std::{collections::BTreeMap, path::Path};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_policy::{Operation, Permission};
use orbist_protocol::Refusal;
use serde::{Deserialize, Serialize};

use super::{LocalShell, Ran, Shell, ToolError, allow_commands, command_record, run_command};
use crate::{
    execution::{self, Hook, Request, Scrubber},
    journal,
};

const HEAVY_CONFIG_KEY: &str = "heavy/config";
const HEAVY_STATUS_KEY: &str = "heavy/last";
const SERVICE_AUTH_KEY: &str = "heavy/service_authorized";
const SERVICE_LAST_KEY: &str = "heavy/service_last";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Load {
    pub cpu_percent: u8,
    pub ram_mib: u64,
}

pub trait LoadProbe {
    fn sample(&mut self) -> Load;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HostLoadProbe;

impl LoadProbe for HostLoadProbe {
    fn sample(&mut self) -> Load {
        orbist_trace::skip!("Reads host load metrics; callers record heavy outcomes");
        sample_host_load()
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_load_percent(loadavg: &str, cpus: usize) -> u8 {
    orbist_trace::skip!("Pure parser for /proc/loadavg percentage");
    let Some(first) = loadavg.split_whitespace().next() else {
        return 0;
    };
    let (whole, frac) = first.split_once('.').unwrap_or((first, "0"));
    let Ok(whole) = whole.parse::<u64>() else {
        return 0;
    };
    let mut digits = frac.bytes().take(2);
    let tens = digits
        .next()
        .and_then(|byte| byte.checked_sub(b'0'))
        .filter(|digit| *digit <= 9)
        .unwrap_or(0);
    let ones = digits
        .next()
        .and_then(|byte| byte.checked_sub(b'0'))
        .filter(|digit| *digit <= 9)
        .unwrap_or(0);
    let hundredths = whole
        .saturating_mul(100)
        .saturating_add(u64::from(tens) * 10 + u64::from(ones));
    let cpus = u64::try_from(cpus.max(1)).unwrap_or(1);
    let percent = (hundredths / cpus).min(100);
    u8::try_from(percent).unwrap_or(100)
}

#[cfg(any(target_os = "linux", test))]
fn parse_meminfo_mib(meminfo: &str) -> u64 {
    orbist_trace::skip!("Pure parser for /proc/meminfo used MiB");
    let mut total = 0_u64;
    let mut available = 0_u64;
    for line in meminfo.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(value) = parts.next().and_then(|raw| raw.parse::<u64>().ok()) else {
            continue;
        };
        if key == "MemTotal:" {
            total = value;
        } else if key == "MemAvailable:" {
            available = value;
        }
    }
    total.saturating_sub(available) / 1024
}

fn sample_host_load() -> Load {
    orbist_trace::skip!("Reads host /proc metrics when available without mutating state");
    #[cfg(target_os = "linux")]
    {
        let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        let cpu_percent = std::fs::read_to_string("/proc/loadavg")
            .map_or(0, |content| parse_load_percent(&content, cpus));
        let ram_mib = std::fs::read_to_string("/proc/meminfo")
            .map_or(0, |content| parse_meminfo_mib(&content));
        Load {
            cpu_percent,
            ram_mib,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Load::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeavyConfig {
    #[serde(default)]
    pub allowlist: Vec<String>,
    #[serde(default)]
    pub pre_hook: Option<String>,
    #[serde(default)]
    pub post_hook: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeavyStatus {
    pub command: String,
    pub succeeded: Option<bool>,
    pub load: Load,
    pub hook_failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeavyReport {
    pub ran: Option<Ran>,
    pub load: Load,
    pub hook_failure: Option<String>,
}

pub struct ShellHooks<'a> {
    pub directory: &'a Path,
    pub pre: Option<String>,
    pub post: Option<String>,
}

impl Hook for ShellHooks<'_> {
    fn before(&mut self, _operation: &str) -> Result<(), String> {
        orbist_trace::skip!(
            "Executes configured pre-hook command; run_heavy records the hook outcome"
        );
        let Some(command) = self
            .pre
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
        else {
            return Ok(());
        };
        let ran = LocalShell {
            directory: self.directory,
        }
        .run(command, super::tools::CommandLimits::default());
        if ran.succeeded {
            Ok(())
        } else {
            let trimmed = ran.output.trim();
            Err(if trimmed.is_empty() {
                "pre-hook failed".to_owned()
            } else {
                trimmed.to_owned()
            })
        }
    }

    fn after(&mut self, _operation: &str, _result: &str) -> Result<(), String> {
        orbist_trace::skip!(
            "Executes configured post-hook command; run_heavy records the hook outcome"
        );
        let Some(command) = self
            .post
            .as_deref()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
        else {
            return Ok(());
        };
        let ran = LocalShell {
            directory: self.directory,
        }
        .run(command, super::tools::CommandLimits::default());
        if ran.succeeded {
            Ok(())
        } else {
            let trimmed = ran.output.trim();
            Err(if trimmed.is_empty() {
                "post-hook failed".to_owned()
            } else {
                trimmed.to_owned()
            })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
}

impl Platform {
    #[must_use]
    pub fn current() -> Self {
        orbist_trace::skip!("Pure compile-time platform detection");
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceAction {
    RestartFsevents,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceReport {
    pub platform: Platform,
    pub authorized: Option<bool>,
    pub actions: Vec<ServiceAction>,
    #[serde(default)]
    pub fseventsd_note: String,
    #[serde(default)]
    pub last_action: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceActionError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[must_use]
pub fn service_actions(platform: Platform) -> &'static [ServiceAction] {
    orbist_trace::skip!("Pure platform gate for service actions");
    match platform {
        Platform::MacOs => &[ServiceAction::RestartFsevents],
        _ => &[],
    }
}

pub fn service_report(
    home: &Coordinator,
    platform: Platform,
) -> Result<ServiceReport, ReplicaError> {
    orbist_trace::skip!("Read-only background service capability report");
    let actions = service_actions(platform).to_vec();
    let authorized = if platform == Platform::MacOs {
        journal::get(home, SERVICE_AUTH_KEY)?
    } else {
        None
    };
    let fseventsd_note = match (platform, authorized) {
        (Platform::MacOs, Some(true)) => {
            "fseventsd background indexing can be restarted on macOS".to_owned()
        }
        (Platform::MacOs, None) => "macOS has not confirmed permission yet".to_owned(),
        (Platform::MacOs, Some(false)) => {
            "fseventsd restart requires authorization on macOS".to_owned()
        }
        _ => String::new(),
    };
    let last_action = journal::get(home, SERVICE_LAST_KEY)?;
    Ok(ServiceReport {
        platform,
        authorized,
        actions,
        fseventsd_note,
        last_action,
    })
}

pub fn execute_host_service_action(action: ServiceAction) -> Result<String, String> {
    orbist_trace::skip!("Invokes host macOS service control; run_service_action records outcome");
    #[cfg(target_os = "macos")]
    {
        match action {
            ServiceAction::RestartFsevents => {
                let output = std::process::Command::new("/bin/launchctl")
                    .args(["kickstart", "-k", "system/com.apple.fseventsd"])
                    .output()
                    .map_err(|error| error.to_string())?;
                if output.status.success() {
                    Ok("fseventsd restarted".to_owned())
                } else {
                    let detail = String::from_utf8_lossy(&output.stderr);
                    let detail = detail.trim();
                    Err(if detail.is_empty() {
                        "launchctl kickstart failed".to_owned()
                    } else {
                        detail.to_owned()
                    })
                }
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = action;
        Err("fseventsd is only supported on macOS".to_owned())
    }
}

pub fn run_service_action(
    home: &mut Coordinator,
    platform: Platform,
    action: ServiceAction,
    confirmed: bool,
    execute: impl FnOnce(ServiceAction) -> Result<String, String>,
) -> Result<String, ServiceActionError> {
    if !service_actions(platform).contains(&action) {
        orbist_trace::event!(
            "heavy.service_refused",
            "reason": "unsupported",
        );
        return Err(Refusal::OutOfScope.into());
    }
    if !confirmed {
        orbist_trace::event!("heavy.service_refused", "reason": "unconfirmed");
        return Err(Refusal::OutOfScope.into());
    }
    let outcome = execute(action);
    let (note, authorized) = match &outcome {
        Ok(message) => (message.clone(), Some(true)),
        Err(error) => {
            let detail = error.to_ascii_lowercase();
            let denied = [
                "permission denied",
                "operation not permitted",
                "not authorized",
            ]
            .iter()
            .any(|reason| detail.contains(reason));
            (format!("failed: {error}"), denied.then_some(false))
        }
    };
    let change = journal::put(SERVICE_LAST_KEY.to_owned(), &note)?;
    let permission = match authorized {
        Some(value) => journal::put(SERVICE_AUTH_KEY.to_owned(), &value)?,
        None => journal::delete(SERVICE_AUTH_KEY.to_owned()),
    };
    home.commit_with(None, &[change, permission])?;
    orbist_trace::event!("heavy.service_action", "ok": outcome.is_ok());
    outcome.map_err(ServiceActionError::Failed)
}

pub fn heavy_config(home: &Coordinator) -> Result<HeavyConfig, ReplicaError> {
    orbist_trace::skip!("Read-only heavy configuration lookup");
    Ok(journal::get(home, HEAVY_CONFIG_KEY)?.unwrap_or_default())
}

pub fn set_heavy_config(home: &mut Coordinator, config: &HeavyConfig) -> Result<(), ToolError> {
    let change = journal::put(HEAVY_CONFIG_KEY.to_owned(), config)?;
    home.commit_with(None, &[change])?;
    orbist_trace::event!(
        "heavy.config_saved",
        "allowlist_len": config.allowlist.len(),
        "has_pre_hook": config.pre_hook.is_some(),
        "has_post_hook": config.post_hook.is_some(),
    );
    Ok(())
}

pub fn heavy_allowlist(home: &Coordinator) -> Result<Vec<String>, ReplicaError> {
    orbist_trace::skip!("Read-only heavy allowlist lookup");
    Ok(heavy_config(home)?.allowlist)
}

pub fn set_heavy_allowlist(home: &mut Coordinator, allowlist: &[String]) -> Result<(), ToolError> {
    orbist_trace::skip!("Delegates allowlist update to set_heavy_config which records the event");
    let mut config = heavy_config(home)?;
    config.allowlist = allowlist.to_vec();
    set_heavy_config(home, &config)
}

pub fn last_heavy_status(home: &Coordinator) -> Result<Option<HeavyStatus>, ReplicaError> {
    orbist_trace::skip!("Read-only last heavy task status lookup");
    journal::get(home, HEAVY_STATUS_KEY)
}

fn save_heavy_status(home: &mut Coordinator, status: &HeavyStatus) -> Result<(), ToolError> {
    orbist_trace::skip!("Persists heavy task summary; run_heavy records the transition");
    let change = journal::put(HEAVY_STATUS_KEY.to_owned(), status)?;
    Ok(home.commit_with(None, &[change])?)
}

#[must_use]
pub fn allowlist_matches(allowlist: &[String], command: &str) -> bool {
    orbist_trace::skip!("Exact command comparison before hooks or shell evaluation");
    !command.trim().is_empty() && allowlist.iter().any(|entry| entry == command)
}

fn masked(scrubber: &Scrubber, text: &str) -> String {
    orbist_trace::skip!("Pure secret redaction helper for heavy hook output");
    let masked = scrubber.text(text);
    masked.value().as_str().unwrap_or_default().to_owned()
}

pub fn run_heavy(
    home: &mut Coordinator,
    journal: &mut impl Durable,
    hooks: &mut impl Hook,
    probe: &mut impl LoadProbe,
    scrubber: &Scrubber,
    shell: &mut impl Shell,
    request: &Request<'_>,
) -> Result<HeavyReport, ToolError> {
    let command = request
        .operation
        .inputs
        .get("command")
        .ok_or(Refusal::OutOfScope)?;
    let allowlist = heavy_allowlist(home)?;
    if !allowlist_matches(&allowlist, command) {
        orbist_trace::event!(
            "heavy.refused",
            "task": request.operation.task,
            "reason": "allowlist",
        );
        return Err(Refusal::OutOfScope.into());
    }
    if let Err(veto) = hooks.before(command) {
        let load = probe.sample();
        let failure = masked(scrubber, &veto);
        save_heavy_status(
            home,
            &HeavyStatus {
                command: masked(scrubber, command),
                succeeded: None,
                load,
                hook_failure: Some(failure.clone()),
            },
        )?;
        orbist_trace::event!(
            "heavy.vetoed",
            "task": request.operation.task,
            "cpu_percent": load.cpu_percent,
            "ram_mib": load.ram_mib,
        );
        return Ok(HeavyReport {
            ran: None,
            load,
            hook_failure: Some(failure),
        });
    }
    let ran = run_command(home, journal, scrubber, shell, request)?;
    let load = probe.sample();
    let failed = hooks
        .after(command, &ran.output)
        .err()
        .map(|failure| masked(scrubber, &failure));
    save_heavy_status(
        home,
        &HeavyStatus {
            command: masked(scrubber, command),
            succeeded: Some(ran.succeeded),
            load,
            hook_failure: failed.clone(),
        },
    )?;
    orbist_trace::event!(
        "heavy.ran",
        "task": request.operation.task,
        "succeeded": ran.succeeded,
        "cpu_percent": load.cpu_percent,
        "ram_mib": load.ram_mib,
        "hook_failed": failed.is_some(),
    );
    Ok(HeavyReport {
        ran: Some(ran),
        load,
        hook_failure: failed,
    })
}

pub fn run_heavy_command(
    home: &mut Coordinator,
    journal: &mut impl Durable,
    directory: &Path,
    task: &str,
    command: &str,
    effect: &str,
) -> Result<HeavyReport, ToolError> {
    orbist_trace::skip!("Delegates to run_heavy_command_with which records the outcome");
    let config = heavy_config(home)?;
    let mut hooks = ShellHooks {
        directory,
        pre: config.pre_hook,
        post: config.post_hook,
    };
    let mut shell = LocalShell { directory };
    let job = HeavyJob {
        task,
        command,
        effect,
    };
    run_heavy_command_with(home, journal, &job, &mut hooks, &mut shell)
}

#[derive(Debug, Clone, Copy)]
pub struct HeavyJob<'a> {
    pub task: &'a str,
    pub command: &'a str,
    pub effect: &'a str,
}

pub fn run_heavy_command_with(
    home: &mut Coordinator,
    journal: &mut impl Durable,
    job: &HeavyJob<'_>,
    hooks: &mut impl Hook,
    shell: &mut impl Shell,
) -> Result<HeavyReport, ToolError> {
    let HeavyJob {
        task,
        command,
        effect,
    } = *job;
    let config = heavy_config(home)?;
    if !allowlist_matches(&config.allowlist, command) {
        orbist_trace::event!(
            "heavy.refused",
            "task": task,
            "reason": "allowlist",
        );
        return Err(Refusal::OutOfScope.into());
    }
    execution::permit(journal, "shell.run", Permission::Allow)?;
    let task_id = TaskId(task.to_owned());
    let record = command_record(home, &task_id)?;
    if !record.is_granted() && record.stopped.is_none() {
        allow_commands(home, &task_id, 3)?;
    }
    let peer = home.identity().clone();
    let operation = Operation {
        actor: "local".into(),
        project: "global".into(),
        task: task.to_owned(),
        attempt: "1".into(),
        step: effect.to_owned(),
        pin: peer.node_key.0.clone(),
        selection: "local".into(),
        action: "shell.run".into(),
        command_revision: 1,
        inputs: BTreeMap::from([("command".to_owned(), command.to_owned())]),
        data_version: "1".into(),
        scope: effect.to_owned(),
        destination: "local".into(),
        policy_revision: execution::policy_revision(journal, "shell.run")?,
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    let request = Request {
        effect,
        operation: &operation,
        peer: &peer,
        now: 0,
    };
    let scrubber = Scrubber::new(Vec::new()).map_err(|_| Refusal::OutOfScope)?;
    let mut probe = HostLoadProbe;
    run_heavy(home, journal, hooks, &mut probe, &scrubber, shell, &request)
}

#[cfg(test)]
mod tests {
    use super::{allowlist_matches, parse_load_percent, parse_meminfo_mib};

    #[test]
    fn allowlist_rejects_empty_outside_and_shell_chaining() {
        let empty: Vec<String> = Vec::new();
        assert!(!allowlist_matches(&empty, "cargo test"));

        let allowed = vec!["cargo test".to_owned(), "echo ok".to_owned()];
        assert!(allowlist_matches(&allowed, "cargo test"));
        assert!(!allowlist_matches(&allowed, "cargo test -p orbist-engine"));
        assert!(allowlist_matches(&allowed, "echo ok"));
        assert!(!allowlist_matches(&allowed, "cargo test; rm -rf /"));
        assert!(!allowlist_matches(&allowed, "cargo test && whoami"));
        assert!(!allowlist_matches(&allowed, "cargo test $(id)"));
        assert!(!allowlist_matches(&allowed, "cargo build"));
        assert!(!allowlist_matches(&allowed, "cargo test2"));
    }

    #[test]
    fn parses_linux_load_and_meminfo_safely() {
        assert_eq!(parse_load_percent("2.00 1.50 1.00 1/100 1234", 4), 50);
        assert_eq!(parse_load_percent("8.50 1.00 1.00 1/100 1234", 4), 100);
        assert_eq!(parse_load_percent("", 4), 0);

        let meminfo = "MemTotal:       16384000 kB\nMemAvailable:    6144000 kB\n";
        assert_eq!(parse_meminfo_mib(meminfo), 10000);
    }
}
