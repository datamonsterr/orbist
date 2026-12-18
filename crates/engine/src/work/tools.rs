use std::{path::Path, process::Command};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::Refusal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    execution::{EffectError, Refused, Request, Scrubber, effect, perform},
    journal,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ran {
    pub succeeded: bool,
    pub output: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandLimits {
    pub timeout: u64,
    pub max_rss: u64,
}

impl Default for CommandLimits {
    fn default() -> Self {
        orbist_trace::skip!("Default seconds and resident bytes for existing grants");
        Self {
            timeout: 1800,
            max_rss: 8 << 30,
        }
    }
}

impl CommandLimits {
    fn requested(self, request: &Request<'_>) -> Result<(Self, bool), Refusal> {
        orbist_trace::skip!("Validate requested values against the existing command grant");
        let requested = |name, ceiling| {
            request.operation.inputs.get(name).map_or(Ok(ceiling), |n| {
                n.parse::<u64>().map_err(|_| Refusal::OutOfScope)
            })
        };
        let timeout = requested("timeout", self.timeout)?;
        let max_rss = requested("max_rss", self.max_rss)?;
        let limits = Self {
            timeout: timeout.min(self.timeout),
            max_rss: max_rss.min(self.max_rss),
        };
        Ok((
            limits,
            timeout != limits.timeout || max_rss != limits.max_rss,
        ))
    }

    fn exceeded(self, seconds: u64, peak: u64) -> Option<String> {
        orbist_trace::skip!("Pure comparison on each process sample");
        if peak > self.max_rss {
            Some(format!("memory limit exceeded (peak RSS {peak} bytes)"))
        } else {
            (seconds >= self.timeout).then(|| "timed out".into())
        }
    }
}

pub trait Shell {
    fn run(&mut self, command: &str, limits: CommandLimits) -> Ran;
}

pub struct LocalShell<'a> {
    pub directory: &'a Path,
}

fn tree_rss<T: Copy + Eq>(
    root: T,
    table: impl ExactSizeIterator<Item = (T, u64)>,
    parent: impl Fn(T) -> Option<T>,
) -> u64 {
    orbist_trace::skip!(
        "Sum resident bytes from one process snapshot, bounded for recycled PID cycles"
    );
    let depth = table.len();
    table
        .filter_map(|(mut pid, bytes)| {
            for _ in 0..depth {
                if pid == root {
                    return Some(bytes);
                }
                pid = parent(pid)?;
            }
            None
        })
        .fold(0, u64::saturating_add)
}

/// Lets a caller learn a monitored command's process id and end it early.
pub struct Observer {
    /// Called once with the process id after the command starts.
    pub started: Box<dyn Fn(u32) + Send>,
    /// Set to end the command and its process group.
    pub stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

fn monitor(
    mut child: Command,
    limits: CommandLimits,
    observer: Option<&Observer>,
) -> std::io::Result<Ran> {
    use std::{
        io::{Read, Seek},
        time::{Duration, Instant},
    };
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    child
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .stdin(std::process::Stdio::null());
    let mut driver = crate::execution::Driver::spawn(child)?;
    let root = Pid::from_u32(driver.0.id());
    if let Some(observer) = observer {
        (observer.started)(driver.0.id());
    }
    let start = Instant::now();
    let mut peak = 0;
    let mut system = System::new();
    loop {
        if let Some(succeeded) = driver.success()? {
            drop(driver);
            let mut output = Vec::new();
            for file in [&mut stdout, &mut stderr] {
                file.rewind()?;
                file.read_to_end(&mut output)?;
            }
            return Ok(Ran {
                succeeded,
                output: String::from_utf8_lossy(&output).into_owned(),
            });
        }
        if observer.is_some_and(|o| o.stop.load(std::sync::atomic::Ordering::Relaxed)) {
            orbist_trace::event!("command.stopped");
            return Ok(Ran {
                succeeded: false,
                output: "stopped".to_owned(),
            });
        }
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            ProcessRefreshKind::new().with_memory(),
        );
        let rss = tree_rss(
            root,
            system.processes().values().map(|p| (p.pid(), p.memory())),
            |pid| system.process(pid).and_then(sysinfo::Process::parent),
        );
        peak = peak.max(rss);
        if let Some(output) = limits.exceeded(start.elapsed().as_secs(), peak) {
            orbist_trace::event!("command.interrupted", "peak_rss": peak, "timeout": limits.timeout);
            return Ok(Ran {
                succeeded: false,
                output,
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Runs `command` under `limits`, reporting its process id to `observer` and
/// ending it when the observer's stop flag is set.
#[must_use]
pub fn run_observed(
    directory: &Path,
    command: &str,
    limits: CommandLimits,
    observer: Option<&Observer>,
) -> Ran {
    orbist_trace::skip!("Monitor records command interruption without logging input");
    let (program, flag) = if cfg!(windows) {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };
    let mut child = Command::new(program);
    child.args([flag, command]).current_dir(directory);
    monitor(child, limits, observer).unwrap_or_else(|error| Ran {
        succeeded: false,
        output: error.to_string(),
    })
}

impl Shell for LocalShell<'_> {
    fn run(&mut self, command: &str, limits: CommandLimits) -> Ran {
        orbist_trace::skip!("run_observed records command interruption without logging input");
        run_observed(self.directory, command, limits, None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Stop {
    #[error("the task has no command grant")]
    Ungranted,
    #[error("the command grant was withdrawn")]
    Withdrawn,
    #[error("the same command kept failing")]
    Repeated,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommandRecord {
    pub stopped: Option<Stop>,
    pub outputs: Vec<String>,
    #[serde(default)]
    pub limits: CommandLimits,
    #[serde(default)]
    pub notice: Option<String>,
    granted: bool,
    limit: u32,
    failing: Option<(Vec<u8>, u32)>,
}

impl CommandRecord {
    #[must_use]
    pub fn is_granted(&self) -> bool {
        orbist_trace::skip!("Read-only check of task command grant state");
        self.granted
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error(transparent)]
    Stopped(#[from] Stop),
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Gate(#[from] Refused),
    #[error(transparent)]
    Effect(#[from] EffectError),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

fn key(task: &TaskId) -> String {
    format!("commands/{}", task.0)
}

pub fn command_record(home: &Coordinator, task: &TaskId) -> Result<CommandRecord, ReplicaError> {
    Ok(journal::get(home, &key(task))?.unwrap_or_default())
}

fn store(home: &mut Coordinator, task: &TaskId, record: &CommandRecord) -> Result<(), ToolError> {
    let change = journal::put(key(task), record)?;
    Ok(home.commit_with(None, &[change])?)
}

pub fn allow_commands(home: &mut Coordinator, task: &TaskId, limit: u32) -> Result<(), ToolError> {
    orbist_trace::skip!("Grant recorded with default limits by allow_limited_commands");
    allow_limited_commands(home, task, limit, CommandLimits::default())
}

pub fn allow_limited_commands(
    home: &mut Coordinator,
    task: &TaskId,
    limit: u32,
    limits: CommandLimits,
) -> Result<(), ToolError> {
    orbist_trace::event!("command.granted","task":task.0,"timeout":limits.timeout,"max_rss":limits.max_rss);
    let record = CommandRecord {
        limits,
        notice: None,
        granted: true,
        limit,
        stopped: None,
        failing: None,
        ..command_record(home, task)?
    };
    store(home, task, &record)
}

pub fn withdraw_commands(home: &mut Coordinator, task: &TaskId) -> Result<(), ToolError> {
    let record = CommandRecord {
        granted: false,
        stopped: Some(Stop::Withdrawn),
        ..command_record(home, task)?
    };
    store(home, task, &record)
}

pub fn run_command(
    home: &mut Coordinator,
    journal: &mut impl Durable,
    scrubber: &Scrubber,
    shell: &mut impl Shell,
    request: &Request<'_>,
) -> Result<Ran, ToolError> {
    let task = TaskId(request.operation.task.clone());
    let command = request
        .operation
        .inputs
        .get("command")
        .ok_or(Refusal::OutOfScope)?;
    let mut record = command_record(home, &task)?;
    if let Some(stop) = record.stopped {
        orbist_trace::event!(
            "tool.command_stopped",
            "task": task.0,
            "reason": format!("{stop:?}"),
        );
        return Err(stop.into());
    }
    if !record.granted {
        orbist_trace::event!(
            "tool.command_stopped",
            "task": task.0,
            "reason": "Ungranted",
        );
        return Err(Stop::Ungranted.into());
    }
    let digest = Sha256::digest(command.as_bytes()).to_vec();
    let failed = match &record.failing {
        Some((known, count)) if *known == digest => *count,
        _ => 0,
    };
    let replay = effect(journal, request.effect)?.is_some();
    if !replay && failed >= record.limit {
        record.stopped = Some(Stop::Repeated);
        store(home, &task, &record)?;
        orbist_trace::event!(
            "tool.command_stopped",
            "task": task.0,
            "reason": "Repeated",
        );
        return Err(Stop::Repeated.into());
    }
    let mut scrubbed_op = request.operation.clone();
    if let Some(cmd) = scrubbed_op.inputs.get_mut("command") {
        scrubber
            .text(cmd)
            .value()
            .as_str()
            .unwrap_or_default()
            .clone_into(cmd);
    }
    let scrubbed_request = Request {
        effect: request.effect,
        operation: &scrubbed_op,
        peer: request.peer,
        now: request.now,
    };
    let (limits, clamped) = record.limits.requested(request)?;
    let recorded = perform(journal, home, &scrubbed_request, || {
        let mut ran = shell.run(command, limits);
        if clamped {
            ran.output = format!(
                "Command limits clamped to {} seconds, {} bytes\n{}",
                limits.timeout, limits.max_rss, ran.output
            );
        }
        let masked = scrubber.text(&ran.output);
        let output = masked.value().as_str().unwrap_or_default();
        format!("{}\n{output}", u8::from(ran.succeeded))
    })?;
    let (status, output) = recorded.split_once('\n').unwrap_or_default();
    let ran = Ran {
        succeeded: status == "1",
        output: output.to_owned(),
    };
    if !replay {
        record.failing = (!ran.succeeded).then_some((digest, failed + 1));
        record.notice = ran
            .output
            .lines()
            .filter(|line| {
                line.starts_with("Command limits clamped")
                    || *line == "timed out"
                    || line.starts_with("memory limit exceeded")
            })
            .take(2)
            .map(|line| line.chars().take(120).collect::<String>())
            .reduce(|a, b| format!("{a}. {b}"));
        record.outputs.push(ran.output.clone());
        store(home, &task, &record)?;
    }
    orbist_trace::event!(
        "tool.command",
        "task": task.0,
        "replay": replay,
        "succeeded": ran.succeeded,
    );
    Ok(ran)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_timeout_and_peak() {
        let table = [(1, 200), (2, 300), (3, 25), (4, 8000)];
        let rss = tree_rss(1, table.into_iter(), |pid| match pid {
            2 => Some(1),
            3 => Some(2),
            _ => None,
        });
        assert_eq!(rss, 525);
        let limits = CommandLimits {
            timeout: 10,
            max_rss: 500,
        };
        assert_eq!(limits.exceeded(9, 500), None);
        assert_eq!(limits.exceeded(10, 500).as_deref(), Some("timed out"));
        assert_eq!(
            limits.exceeded(1, rss).as_deref(),
            Some("memory limit exceeded (peak RSS 525 bytes)")
        );
    }
}
