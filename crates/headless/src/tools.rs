use std::time::{SystemTime, UNIX_EPOCH};

use orbist_domain::{projects::NavigationTarget, tasks::TaskId};
use orbist_engine::{
    desktop::{self, Journal, RunState},
    execution::{self, ORBIST_ACTIONS},
    work,
};
use orbist_fleet::Coordinator;
use orbist_protocol::{Capture, Command, NodeKey, RequestId};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::view::{self, PRINCIPAL};

pub(crate) struct Declared {
    pub name: &'static str,
    pub description: &'static str,
    pub required: &'static [&'static str],
    pub optional: &'static [&'static str],
}

pub(crate) const APPROVAL: &str = "approval_request";

pub(crate) const DECLARED: [Declared; 9] = [
    Declared {
        name: "system1_requery",
        description: "Read a bounded page of approved tool output",
        required: &["handle", "offset", "limit"],
        optional: &[],
    },
    Declared {
        name: "task_create",
        description: "Create a task and queue it for a crewmate. mate is global or project/<number>",
        required: &["text"],
        optional: &["mate"],
    },
    Declared {
        name: "task_status",
        description: "Read the status and latest note of a task, by default your own",
        required: &[],
        optional: &["task"],
    },
    Declared {
        name: "task_assign",
        description: "Place a task on a paired worker device",
        required: &["task", "worker"],
        optional: &[],
    },
    Declared {
        name: "crew_launch",
        description: "Queue a new run for a task that is not running",
        required: &["task"],
        optional: &[],
    },
    Declared {
        name: "crew_steer",
        description: "Send a correction to the crewmate working on a task",
        required: &["task", "message"],
        optional: &["generation"],
    },
    Declared {
        name: APPROVAL,
        description: "Ask the captain to allow an action and wait for the decision",
        required: &["summary"],
        optional: &[],
    },
    Declared {
        name: "runbook_read",
        description: "Read an enabled runbook of your project",
        required: &["name"],
        optional: &[],
    },
    Declared {
        name: "report_publish",
        description: "Publish a progress report on your task",
        required: &["body"],
        optional: &[],
    },
];

#[derive(Deserialize)]
struct Create {
    text: String,
    mate: Option<String>,
}

#[derive(Deserialize)]
struct Status {
    task: Option<String>,
}

#[derive(Deserialize)]
struct Assign {
    task: String,
    worker: String,
}

#[derive(Deserialize)]
struct Target {
    task: String,
}

#[derive(Deserialize)]
struct Steer {
    task: String,
    message: String,
    generation: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Report {
    body: String,
}

fn text(error: impl Into<Box<dyn std::error::Error>>) -> String {
    error.into().to_string()
}

fn read<T: DeserializeOwned>(arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(text)
}

pub(crate) fn offered(home: &mut Coordinator, agent: &str) -> Result<Vec<String>, String> {
    if !desktop::runs(home)
        .map_err(text)?
        .iter()
        .any(|run| run.task == agent)
    {
        return Err(format!("no run is known for {agent}"));
    }
    let toolset = execution::toolset(&Journal(home), agent).map_err(text)?;
    if toolset.excess() > 0 {
        return Err(format!(
            "{} tools exceed the limit of {}",
            toolset.tools.len(),
            toolset.limit
        ));
    }
    Ok(toolset
        .tools
        .into_iter()
        .filter(|tool| ORBIST_ACTIONS.contains(&tool.as_str()) || tool == "system1_requery")
        .collect())
}

fn known(home: &mut Coordinator, task: &str) -> Result<(NavigationTarget, Value), String> {
    let latest = view::read(home).map_err(text)?;
    latest
        .mates
        .into_iter()
        .find_map(|mate| {
            let target = mate.target;
            mate.crew
                .into_iter()
                .find(|crew| crew.task == task)
                .map(|crew| (target, json!(crew)))
        })
        .ok_or_else(|| format!("no task {task}"))
}

fn launch(home: &mut Coordinator, task: &str) -> Result<Value, String> {
    let held = desktop::runs(home)
        .map_err(text)?
        .into_iter()
        .find(|run| run.task == task);
    if held.is_some_and(|run| matches!(run.state, RunState::Waiting | RunState::Working)) {
        return Err(format!("{task} is already running"));
    }
    desktop::queue_run(home, task).map_err(text)?;
    Ok(json!({ "task": task }))
}

fn create(home: &mut Coordinator, agent: &str, wanted: Create) -> Result<Value, String> {
    let mate = wanted
        .mate
        .unwrap_or_else(|| NavigationTarget::Global.conversation().0);
    let target = view::read(home)
        .map_err(text)?
        .mates
        .into_iter()
        .find(|known| known.id == mate)
        .map(|known| known.target)
        .ok_or_else(|| format!("no mate {mate}"))?;
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let command = Command::Ask {
        request: RequestId(format!("actions/{agent}/{since}")),
        target,
        capture: Capture::Typed(wanted.text),
    };
    let receipt = work::submit(home, PRINCIPAL, &command)
        .map_err(text)?
        .ok_or_else(|| "nothing was asked".to_owned())?;
    launch(home, &receipt.task.0)
}

fn assign(home: &mut Coordinator, wanted: &Assign) -> Result<Value, String> {
    known(home, &wanted.task)?;
    let task = TaskId(wanted.task.clone());
    let worker = NodeKey(wanted.worker.clone());
    if home
        .assignments()
        .any(|(attempt, _)| attempt.task_id == task)
    {
        work::move_task(home, &task, &worker).map_err(text)?;
    } else {
        work::start_task(home, &task, &worker).map_err(text)?;
    }
    Ok(json!({ "task": wanted.task, "worker": wanted.worker }))
}

fn runbook(home: &mut Coordinator, agent: &str, name: &str) -> Result<Value, String> {
    let (target, _) = known(home, agent)?;
    desktop::runbooks(home)
        .map_err(text)?
        .into_iter()
        .find(|book| {
            book.enabled && book.name == name && target == NavigationTarget::Project(book.project)
        })
        .map(|book| json!({ "name": book.name, "steps": book.steps }))
        .ok_or_else(|| format!("no enabled runbook {name} in your project"))
}

pub(crate) fn act(
    home: &mut Coordinator,
    agent: &str,
    name: &str,
    arguments: Value,
) -> Result<Value, String> {
    match name {
        "task_create" => create(home, agent, read(arguments)?),
        "task_status" => {
            let wanted: Status = read(arguments)?;
            known(home, wanted.task.as_deref().unwrap_or(agent)).map(|(_, crew)| crew)
        }
        "task_assign" => assign(home, &read(arguments)?),
        "crew_launch" => {
            let wanted: Target = read(arguments)?;
            known(home, &wanted.task)?;
            launch(home, &wanted.task)
        }
        "crew_steer" => {
            let wanted: Steer = read(arguments)?;
            let captain = home.identity().clone();
            let task = TaskId(wanted.task);
            let generation = match wanted.generation {
                Some(named) => named.parse().map_err(text)?,
                None => work::generation(home, &task).map_err(text)?,
            };
            work::steer(home, &captain, &task, generation, &wanted.message).map_err(text)?;
            Ok(json!({ "task": task.0, "generation": generation.to_string() }))
        }
        "runbook_read" => {
            let wanted: Named = read(arguments)?;
            runbook(home, agent, &wanted.name)
        }
        "report_publish" => {
            let wanted: Report = read(arguments)?;
            desktop::publish_report(home, agent, &wanted.body).map_err(text)?;
            Ok(json!({ "task": agent }))
        }
        other => Err(format!("no action {other}")),
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use orbist_protocol::{PeerIdentity, TailnetId};
    use orbist_store::Store;

    use super::*;

    #[test]
    fn the_first_mate_steers_a_live_task_and_a_stale_correction_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let identity = PeerIdentity {
            node_key: NodeKey("local".to_owned()),
            tailnet_id: TailnetId("local".to_owned()),
            device_name: "desk".to_owned(),
        };
        let store = Store::open(&folder.path().join("orbist.redb")).unwrap();
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let mut home = Coordinator::restore(identity, address, store).unwrap();
        let ask = Command::Ask {
            request: RequestId("first".to_owned()),
            target: NavigationTarget::Global,
            capture: Capture::Typed("write the notes".to_owned()),
        };
        let task = work::submit(&mut home, PRINCIPAL, &ask)
            .unwrap()
            .unwrap()
            .task;
        desktop::queue_run(&mut home, &task.0).unwrap();
        let steer =
            |home: &mut Coordinator, arguments: Value| act(home, "global", "crew_steer", arguments);

        let sent = steer(&mut home, json!({ "task": task.0, "message": "shorter" })).unwrap();
        assert_eq!(sent["generation"], "0");
        assert_eq!(work::pending(&home, &task).unwrap().len(), 1);

        work::switch_model(&mut home, &task).unwrap();
        let late = json!({ "task": task.0, "message": "older", "generation": "0" });
        assert_eq!(steer(&mut home, late), Err("stale".to_owned()));
        assert_eq!(work::pending(&home, &task).unwrap().len(), 0);
        let again = json!({ "task": task.0, "message": "newer", "generation": "1" });
        steer(&mut home, again).unwrap();
        assert_eq!(work::pending(&home, &task).unwrap().len(), 1);
    }
}
