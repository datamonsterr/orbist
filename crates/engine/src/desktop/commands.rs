use std::{collections::BTreeMap, path::Path};

use orbist_domain::tasks::TaskId;
use orbist_fleet::{Applied, Coordinator, FileInstaller, Job, Processes};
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

pub fn run_task_command(
    home: &mut Coordinator,
    data: &Path,
    task: &str,
    command: &str,
) -> Result<work::Ran, String> {
    let mut journal = open_journal(data)?;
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
    let request = execution::Request {
        effect: &step,
        operation: &operation,
        peer: &peer,
        now: home.now().0,
    };
    let mut shell = work::LocalShell {
        directory: &directory,
    };
    let ran = work::run_command(home, &mut journal, &scrubber, &mut shell, &request)
        .map_err(|error| error.to_string())?;
    orbist_trace::event!("command.ran", "task": task, "succeeded": ran.succeeded);
    Ok(ran)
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

/// The job scope heavy jobs are registered under for cleanup.
pub const HEAVY_SCOPE: &str = "heavy";
const SETTINGS_FILE: &str = "settings.redb";
const SETTINGS_DIR: &str = "settings";

/// Drops the registered heavy jobs whose process has ended.
fn reap_heavy_jobs(home: &mut Coordinator) -> Result<(), String> {
    orbist_trace::skip!("Bookkeeping; start and status requests record outcomes");
    let ended: Vec<u32> = super::jobs(home)
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|job| job.scope == HEAVY_SCOPE && super::HostProcesses.identity(job.pid).is_none())
        .map(|job| job.pid)
        .collect();
    for pid in ended {
        super::remove_job(home, HEAVY_SCOPE, pid).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Starts an allowlisted heavy command in the background, one at a time,
/// through the same allowlist, hooks, load report and command limits as
/// [`work::run_heavy_command`]. A machine over the load limit holds the job
/// first (`the machine is busy`). The running process is registered under
/// [`HEAVY_SCOPE`] so `CheckProcess` can find it after a crash. Read progress
/// with [`heavy_status`] and end it with [`stop_heavy_job`].
pub fn start_heavy_command(
    home: &mut Coordinator,
    data: &Path,
    task: &str,
    command: &str,
) -> Result<work::HeavyReport, String> {
    if work::heavy_running() {
        orbist_trace::event!("heavy.refused", "reason": "running");
        return Err("a heavy job is already running".to_owned());
    }
    let load = work::LoadProbe::sample(&mut work::HostLoadProbe);
    if let Err(busy) = work::admit(load, work::Limits::default()) {
        orbist_trace::event!("heavy.held", "task": task, "cpu_percent": load.cpu_percent);
        return Err(busy.to_string());
    }
    reap_heavy_jobs(home)?;
    let mut journal =
        Store::open(&data.join("heavy-journal.redb")).map_err(|error| error.to_string())?;
    let config = work::heavy_config(home).map_err(|error| error.to_string())?;
    let effect = format!("heavy-{task}-{}", home.now().0);
    let mut hooks = work::BeforeOnly(work::ShellHooks {
        directory: data,
        pre: config.pre_hook,
        post: None,
    });
    let mut shell = work::DetachedShell::new(data, config.post_hook);
    let job = work::HeavyJob {
        task,
        command,
        effect: &effect,
    };
    let report = work::run_heavy_command_with(home, &mut journal, &job, &mut hooks, &mut shell)
        .map_err(|error| error.to_string())?;
    if let Some(pid) = shell.pid()
        && let Some(identity) = super::HostProcesses.identity(pid)
    {
        let registered = Job {
            pid,
            identity,
            scope: HEAVY_SCOPE.to_owned(),
        };
        orbist_fleet::register_job(&mut super::Journal(home), &registered)
            .map_err(|error| error.to_string())?;
    }
    orbist_trace::event!("heavy.started", "task": task, "started": report.ran.is_some(),
        "hook_failed": report.hook_failure.is_some());
    Ok(report)
}

/// The heavy gate and job state of this computer: whether a new job would be
/// held and why, the running job and how the last one ended.
pub fn heavy_status(home: &mut Coordinator) -> Result<serde_json::Value, String> {
    orbist_trace::skip!("Read-only poll of the heavy gate");
    if !work::heavy_running() {
        reap_heavy_jobs(home)?;
    }
    let limits = work::Limits::default();
    let state = work::heavy_state(work::LoadProbe::sample(&mut work::HostLoadProbe), limits);
    Ok(serde_json::json!({
        "busy": state.busy.is_some(),
        "reason": state.busy.map(|busy| busy.to_string()),
        "cpu_percent": state.load.cpu_percent,
        "max_cpu_percent": limits.max_cpu_percent,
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
    }))
}

/// Stops the running heavy job and its process group.
pub fn stop_heavy_job() -> Result<(), String> {
    if work::stop_heavy() {
        Ok(())
    } else {
        Err("there is no heavy job to stop".to_owned())
    }
}

/// Applies one named setting to this computer through
/// [`orbist_fleet::apply_setting`] with the production
/// [`orbist_fleet::FileInstaller`] and returns the verified receipt.
///
/// `revision` must rise for a changed value; repeating a recorded revision
/// returns the recorded receipt without writing. Names may hold ASCII letters,
/// digits, `-`, `_` and interior dots; any other name is refused. Receipts
/// live in `settings.redb` and values in the `settings` folder of `data`. The
/// per-device settings picker calls this.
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
