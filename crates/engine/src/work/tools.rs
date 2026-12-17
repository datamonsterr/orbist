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

pub trait Shell {
    fn run(&mut self, command: &str) -> Ran;
}

pub struct LocalShell<'a> {
    pub directory: &'a Path,
}

impl Shell for LocalShell<'_> {
    fn run(&mut self, command: &str) -> Ran {
        let (program, flag) = if cfg!(windows) {
            ("cmd", "/C")
        } else {
            ("sh", "-c")
        };
        match Command::new(program)
            .args([flag, command])
            .current_dir(self.directory)
            .output()
        {
            Ok(finished) => Ran {
                succeeded: finished.status.success(),
                output: format!(
                    "{}{}",
                    String::from_utf8_lossy(&finished.stdout),
                    String::from_utf8_lossy(&finished.stderr)
                ),
            },
            Err(error) => Ran {
                succeeded: false,
                output: error.to_string(),
            },
        }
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
    let record = CommandRecord {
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
    let recorded = perform(journal, home, &scrubbed_request, || {
        let ran = shell.run(command);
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
