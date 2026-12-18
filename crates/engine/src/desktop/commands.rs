use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Applied, Coordinator, FileInstaller};
use orbist_policy::{Operation, Permission};
use orbist_store::{Export, Scope, Store};

use crate::{execution, work};

const ACTION: &str = "shell.run";
const JOURNAL_FILE: &str = "commands.redb";

fn open_journal(data: &Path) -> Result<Store, String> {
    orbist_trace::skip!("Storage helper for the task command journal; callers record outcomes");
    Store::open(&data.join(JOURNAL_FILE)).map_err(|error| error.to_string())
}

pub fn allow_task_commands(
    home: &mut Coordinator,
    data: &Path,
    task: &str,
    limit: u32,
) -> Result<(), String> {
    let mut journal = open_journal(data)?;
    execution::permit(&mut journal, ACTION, Permission::Allow)
        .map_err(|error| error.to_string())?;
    let limits = execution::limits::policy(&super::Journal(home), task)
        .map_err(|error| error.to_string())?;
    work::allow_limited_commands(home, &TaskId(task.to_owned()), limit, limits.commands)
        .map_err(|error| error.to_string())?;
    orbist_trace::event!("command.granted", "task": task, "limit": limit);
    Ok(())
}

/// The job scope every task command is registered under.
pub const JOB_SCOPE: &str = "commands";
const JOBS_FILE: &str = "jobs.redb";
const SETTINGS_FILE: &str = "settings.redb";
const SETTINGS_DIR: &str = "settings";
const HOOKS_DIR: &str = "hooks";

struct Prepared {
    journal: Store,
    directory: PathBuf,
    scrubber: execution::Scrubber,
    step: String,
    operation: Operation,
}

fn prepare(home: &Coordinator, data: &Path, task: &str, command: &str) -> Result<Prepared, String> {
    orbist_trace::skip!("Builds the operation; callers record the outcome");
    let journal = open_journal(data)?;
    let task_id = TaskId(task.to_owned());
    let directory = super::runs(home)
        .ok()
        .and_then(|runs| {
            runs.into_iter()
                .find(|run| run.task == task && run.directory.is_dir())
                .map(|run| run.directory)
        })
        .unwrap_or_else(|| data.to_path_buf());
    let scrubber =
        execution::Scrubber::new(std::iter::empty()).map_err(|error| error.to_string())?;
    let next = work::command_record(home, &task_id).map_or(0, |record| record.outputs.len()) + 1;
    let step = format!("cmd-{task}-{next}");
    let peer = home.identity().clone();
    let policy_revision =
        execution::policy_revision(&journal, ACTION).map_err(|error| error.to_string())?;
    let operation = Operation {
        actor: "local".into(),
        project: "global".into(),
        task: task.to_owned(),
        attempt: "1".into(),
        step: step.clone(),
        pin: peer.node_key.0.clone(),
        selection: "local".into(),
        action: ACTION.into(),
        command_revision: 1,
        inputs: BTreeMap::from([("command".to_owned(), command.to_owned())]),
        data_version: "1".into(),
        scope: step.clone(),
        destination: "local".into(),
        policy_revision,
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    Ok(Prepared {
        journal,
        directory,
        scrubber,
        step,
        operation,
    })
}

pub fn run_task_command(
    home: &mut Coordinator,
    data: &Path,
    task: &str,
    command: &str,
) -> Result<work::Ran, String> {
    let mut prepared = prepare(home, data, task, command)?;
    let peer = home.identity().clone();
    let request = execution::Request {
        effect: &prepared.step,
        operation: &prepared.operation,
        peer: &peer,
        now: home.now().0,
    };
    let mut jobs = Store::open(&data.join(JOBS_FILE)).map_err(|error| error.to_string())?;
    let mut shell = work::TrackedShell {
        directory: &prepared.directory,
        journal: &mut jobs,
        scope: JOB_SCOPE,
    };
    let ran = work::run_command(
        home,
        &mut prepared.journal,
        &prepared.scrubber,
        &mut shell,
        &request,
    )
    .map_err(|error| error.to_string())?;
    orbist_trace::event!("command.ran", "task": task, "succeeded": ran.succeeded);
    Ok(ran)
}

/// Starts a granted task command in the background under the load gate and
/// the pre and post hooks in `<data>/hooks`, one heavy job at a time. A busy
/// or memory-starved machine holds the command before it starts; a `pre` hook
/// that exits non-zero vetoes it. Read progress with [`heavy_status`] and end
/// it with [`stop_heavy_job`].
pub fn run_heavy_command(
    home: &mut Coordinator,
    data: &Path,
    task: &str,
    command: &str,
) -> Result<work::HeavyReport, String> {
    if work::heavy_running() {
        orbist_trace::event!("heavy.refused", "reason": "running");
        return Err("a heavy job is already running".to_owned());
    }
    let mut probe = work::SystemLoad;
    if let Err(busy) = work::admit(work::LoadProbe::sample(&mut probe), work::Limits::default()) {
        orbist_trace::event!("heavy.held", "task": task, "reason": busy.to_string());
        return Err(busy.to_string());
    }
    let mut prepared = prepare(home, data, task, command)?;
    let peer = home.identity().clone();
    let request = execution::Request {
        effect: &prepared.step,
        operation: &prepared.operation,
        peer: &peer,
        now: home.now().0,
    };
    let mut jobs = Store::open(&data.join(JOBS_FILE)).map_err(|error| error.to_string())?;
    let mut shell = work::DetachedShell {
        directory: &prepared.directory,
        journal: &mut jobs,
        scope: JOB_SCOPE,
        started: None,
    };
    let mut hooks = work::BeforeOnly(work::CommandHooks::new(data.join(HOOKS_DIR)));
    let report = work::run_heavy(
        home,
        &mut prepared.journal,
        &mut hooks,
        &mut probe,
        &prepared.scrubber,
        &mut shell,
        &request,
    )
    .map_err(|error| error.to_string())?;
    let started = shell.started.take();
    drop(shell);
    drop(jobs);
    if let Some(started) = started {
        work::watch_heavy(
            started,
            data.join(JOBS_FILE),
            data.join(HOOKS_DIR),
            command.to_owned(),
        );
    }
    orbist_trace::event!("heavy.ran", "task": task, "started": report.ran.is_some(),
        "hook_failed": report.hook_failure.is_some(), "cpu_percent": report.load.cpu_percent);
    Ok(report)
}

/// The heavy gate and job state of this computer: whether a new job would be
/// held and why, the running job and how the last one ended.
#[must_use]
pub fn heavy_status() -> serde_json::Value {
    orbist_trace::skip!("Read-only poll of the heavy gate");
    let limits = work::Limits::default();
    let state = work::heavy_state(work::LoadProbe::sample(&mut work::SystemLoad), limits);
    serde_json::json!({
        "busy": state.busy.is_some(),
        "reason": state.busy.map(|busy| busy.to_string()),
        "cpu_percent": state.load.cpu_percent,
        "free_mib": state.load.ram_mib,
        "max_cpu_percent": limits.max_cpu_percent,
        "min_free_mib": limits.min_free_mib,
        "running": state.running.map(|running| serde_json::json!({
            "command": running.command,
            "pid": running.pid,
            "seconds": running.started.elapsed().as_secs(),
        })),
        "last": state.last.map(|last| serde_json::json!({
            "succeeded": last.succeeded,
            "stopped": last.stopped,
            "output": last.output,
            "hook_failure": last.hook_failure,
        })),
    })
}

/// Stops the running heavy job's process group.
pub fn stop_heavy_job() -> Result<(), String> {
    if work::stop_heavy() {
        Ok(())
    } else {
        Err("there is no heavy job to stop".to_owned())
    }
}

/// Stops the process groups Orbist registered for `scope` that are still the
/// recorded process. Task commands register under [`JOB_SCOPE`].
pub fn cleanup_task_jobs(data: &Path, scope: &str) -> Result<orbist_fleet::Cleanup, String> {
    let mut jobs = Store::open(&data.join(JOBS_FILE)).map_err(|error| error.to_string())?;
    let cleanup = orbist_fleet::cleanup_jobs(&mut jobs, &mut work::SystemProcesses, scope)
        .map_err(|error| error.to_string())?;
    orbist_trace::event!("jobs.cleaned", "scope": scope,
        "terminated": cleanup.terminated.len(), "unresolved": cleanup.unresolved.len());
    Ok(cleanup)
}

/// Applies one setting to this computer through [`orbist_fleet::apply_setting`]
/// with the production [`orbist_fleet::FileInstaller`], and returns the
/// verified receipt. `revision` must rise for a changed value; a repeat of a
/// recorded revision returns the recorded receipt. This is the entry point the
/// per-device settings picker calls.
pub fn apply_device_setting(
    data: &Path,
    name: &str,
    revision: u64,
    value: &str,
) -> Result<Applied, String> {
    let mut journal = Store::open(&data.join(SETTINGS_FILE)).map_err(|error| error.to_string())?;
    let mut installer = FileInstaller::new(data.join(SETTINGS_DIR));
    let wanted = Applied {
        name: name.to_owned(),
        revision,
        value: value.to_owned(),
    };
    match orbist_fleet::apply_setting(&mut journal, &mut installer, &wanted) {
        Ok(receipt) => {
            orbist_trace::event!("setting.applied", "name": name, "revision": receipt.revision);
            Ok(receipt)
        }
        Err(error) => {
            orbist_trace::event!("setting.refused", "name": name);
            Err(error.to_string())
        }
    }
}

/// The receipts of every setting applied to this computer.
pub fn applied_device_settings(data: &Path) -> Result<Vec<Applied>, String> {
    orbist_trace::skip!("Read-only listing");
    let journal = Store::open(&data.join(SETTINGS_FILE)).map_err(|error| error.to_string())?;
    orbist_fleet::applied_settings(&journal).map_err(|error| error.to_string())
}

pub fn export_history(home: &Coordinator) -> Result<Export, String> {
    let records = home
        .records(Scope::Engine)
        .map_err(|error| error.to_string())?;
    let scrubber =
        execution::Scrubber::new(std::iter::empty()).map_err(|error| error.to_string())?;
    let exported = work::history_export(Export { schema: 1, records }, &scrubber);
    orbist_trace::event!("history.exported", "records": exported.records.len());
    Ok(exported)
}
