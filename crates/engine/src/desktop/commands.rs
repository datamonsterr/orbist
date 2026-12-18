use std::{collections::BTreeMap, path::Path};

use orbist_domain::tasks::TaskId;
use orbist_fleet::Coordinator;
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
