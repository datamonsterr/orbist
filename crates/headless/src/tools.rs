mod projects;
use std::time::{SystemTime, UNIX_EPOCH};

use orbist_domain::{projects::NavigationTarget, tasks::TaskId};
use orbist_engine::{
    desktop::{self, Journal, RunState},
    execution::{self, ORBIST_ACTIONS, Toolset},
    work,
};
use orbist_fleet::Coordinator;
use orbist_protocol::{Capture, Command, NodeKey, RequestId};
use orbist_remote::context::{
    Catalog, CatalogEntry, DEFAULT_DISCOVER_LIMIT, MAX_DISCOVER_BYTES, MAX_SCHEMA_BYTES, Tool,
};
use orbist_store::Scope;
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
pub(crate) const TOOL_DISCOVER: &str = "tool_discover";
pub(crate) const TOOL_SCHEMA: &str = "tool_schema";
const MCP_CATALOG_PREFIX: &str = "mcp-catalog/";

pub(crate) const DECLARED: [Declared; 12] = [
    Declared {
        name: "system1_requery",
        description: "Read a bounded page of approved tool output",
        required: &["handle", "offset", "limit"],
        optional: &[],
    },
    Declared {
        name: "task_create",
        description: "Create a task and queue it for a crewmate, or hold it with backlog=true. mate is global or project/<number>. Supply criteria or No automated check.",
        required: &["text", "criteria"],
        optional: &["mate", "backlog"],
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
        description: "Queue a new run for a task, or open/revise/run a dependency plan with plan, action (open, revise, run) and steps (JSON array of {id, work, parents, tags}). Supply criteria or No automated check.",
        required: &["criteria"],
        optional: &["task", "plan", "action", "steps"],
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
        description: "Publish progress. As independent reviewer open a review with review_order (comma-separated task IDs in prerequisite order) and body (brief). Each listed task sends body and optional evidence with reviewer (review task ID) and revision. Read untrusted reports via task_status. When review.ready, submit reviewer evidence as body with reviewer set to yourself and revision.",
        required: &["body"],
        optional: &["review_order", "reviewer", "revision", "evidence"],
    },
    Declared {
        name: "project",
        description: "Global only. create with name and folder or HTTPS repo. Omit unknown folder to ask once with picker. Never search disk. Use home, board or settings to navigate, progress or usage for output cards. Supply name or project/id.",
        required: &["action"],
        optional: &["name", "folder", "repo"],
    },
    Declared {
        name: TOOL_DISCOVER,
        description: "Search authorized optional MCP tools by keyword",
        required: &[],
        optional: &["query", "limit"],
    },
    Declared {
        name: TOOL_SCHEMA,
        description: "Read the bounded input schema of one authorized MCP tool",
        required: &["path"],
        optional: &[],
    },
];

#[derive(Deserialize)]
struct Create {
    criteria: String,
    text: String,
    mate: Option<String>,
    backlog: Option<String>,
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
struct LaunchArgs {
    criteria: String,
    task: Option<String>,
    plan: Option<String>,
    action: Option<String>,
    steps: Option<String>,
}

#[derive(Deserialize)]
struct StepInput {
    id: String,
    work: String,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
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
    review_order: Option<String>,
    reviewer: Option<String>,
    revision: Option<String>,
    evidence: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Discover {
    query: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SchemaRequest {
    path: String,
}

fn text(error: impl Into<Box<dyn std::error::Error>>) -> String {
    error.into().to_string()
}

fn read<T: DeserializeOwned>(arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(text)
}

fn is_builtin(tool: &str) -> bool {
    orbist_trace::skip!("is_builtin is a pure read over its arguments and records nothing");
    ORBIST_ACTIONS.contains(&tool)
        || tool == "system1_requery"
        || tool == TOOL_DISCOVER
        || tool == TOOL_SCHEMA
}

fn tools_revoked(home: &Coordinator, agent: &str) -> Result<bool, String> {
    orbist_trace::skip!("tools_revoked is a pure read over its arguments and records nothing");
    let key = format!("tools-revoked/{agent}");
    let revoked = home
        .records(Scope::Engine)
        .map_err(text)?
        .into_iter()
        .find(|record| record.key == key)
        .map(|record| serde_json::from_value::<bool>(record.value))
        .transpose()
        .map_err(text)?
        .unwrap_or(false);
    Ok(revoked)
}

fn catalog_entries(home: &Coordinator) -> Result<Vec<CatalogEntry>, String> {
    orbist_trace::skip!("Lists catalog entries for display");
    let mut records: Vec<_> = home
        .records(Scope::Engine)
        .map_err(text)?
        .into_iter()
        .filter(|record| record.key.starts_with(MCP_CATALOG_PREFIX))
        .collect();
    records.sort_by(|left, right| left.key.cmp(&right.key));
    records
        .into_iter()
        .map(|record| serde_json::from_value::<CatalogEntry>(record.value).map_err(text))
        .collect()
}

fn validated_toolset(home: &mut Coordinator, agent: &str) -> Result<Toolset, String> {
    orbist_trace::skip!(
        "validated_toolset is a pure decision or conversion and the caller records the outcome"
    );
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
    Ok(toolset)
}

fn with_authorized_catalog<T>(
    home: &Coordinator,
    agent: &str,
    toolset: &Toolset,
    action: impl FnOnce(&Catalog<'_>) -> Result<T, String>,
) -> Result<T, String> {
    orbist_trace::skip!("Scopes a closure to the authorized catalog and records nothing itself");
    let revoked = tools_revoked(home, agent)?;
    let grants = work::grants(home, agent).map_err(text)?;
    let entries = catalog_entries(home)?;
    let tools: Vec<Tool<'_>> = entries.iter().map(CatalogEntry::as_tool).collect();
    let authorized = |path: &str| {
        !revoked
            && !is_builtin(path)
            && toolset.tools.iter().any(|allowed| allowed == path)
            && grants
                .iter()
                .any(|grant| grant == path || grant.split('+').any(|part| part == path))
    };
    let catalog = Catalog {
        tools: &tools,
        authorized: &authorized,
    };
    action(&catalog)
}

pub(crate) fn offered(home: &mut Coordinator, agent: &str) -> Result<Vec<String>, String> {
    orbist_trace::skip!("offered is a pure read over its arguments and records nothing");
    let toolset = validated_toolset(home, agent)?;
    let mut listed: Vec<String> = toolset
        .tools
        .iter()
        .filter(|tool| {
            ORBIST_ACTIONS.contains(&tool.as_str()) || tool.as_str() == "system1_requery"
        })
        .cloned()
        .collect();
    if desktop::task_of(home, agent)
        .map_err(text)?
        .is_none_or(|task| task.target != NavigationTarget::Global)
    {
        listed.retain(|tool| tool != "project");
    }
    let has_optional = with_authorized_catalog(home, agent, &toolset, |catalog| {
        Ok(!catalog.discover("", 1).is_empty())
    })?;
    if (has_optional || toolset.tools.iter().any(|tool| tool == TOOL_DISCOVER))
        && !listed.iter().any(|tool| tool == TOOL_DISCOVER)
    {
        listed.push(TOOL_DISCOVER.to_owned());
    }
    if (has_optional || toolset.tools.iter().any(|tool| tool == TOOL_SCHEMA))
        && !listed.iter().any(|tool| tool == TOOL_SCHEMA)
    {
        listed.push(TOOL_SCHEMA.to_owned());
    }
    Ok(listed)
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

fn launch(
    home: &mut Coordinator,
    agent: &str,
    task: &str,
    criteria: &str,
) -> Result<Value, String> {
    orbist_trace::skip!(
        "Tool launch carrying arguments and environment, so none of it is recorded"
    );
    let held = desktop::runs(home)
        .map_err(text)?
        .into_iter()
        .find(|run| run.task == task);
    if held.is_some_and(|run| {
        matches!(
            run.state,
            RunState::Waiting | RunState::WaitingOnUser | RunState::Working
        )
    }) {
        return Err(format!("{task} is already running"));
    }
    desktop::fleet::delegate(home, agent, task, criteria).map_err(text)?;
    desktop::queue_run(home, task).map_err(text)?;
    Ok(json!({ "task": task }))
}

fn validate_criteria(criteria: &str) -> Result<(), String> {
    orbist_trace::skip!("Validate private tool arguments before any task or plan mutation");
    if criteria.trim().is_empty() {
        return Err("Provide criteria or explicitly waive with No automated check".into());
    }
    Ok(())
}

fn create(home: &mut Coordinator, agent: &str, wanted: Create) -> Result<Value, String> {
    orbist_trace::skip!("Delegate records only parent and task identifiers after validation");
    validate_criteria(&wanted.criteria)?;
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
    orbist_trace::event!("tool.task_created", "task": receipt.task.0);
    if wanted
        .backlog
        .as_deref()
        .is_some_and(|flag| flag.eq_ignore_ascii_case("true"))
    {
        desktop::fleet::delegate(home, agent, &receipt.task.0, &wanted.criteria).map_err(text)?;
        work::set_task_backlog(home, &receipt.task, true).map_err(text)?;
        return Ok(json!({ "task": receipt.task.0, "backlogged": true }));
    }
    launch(home, agent, &receipt.task.0, &wanted.criteria)
}

fn parse_steps(raw: &str) -> Result<Vec<orbist_domain::plan::Step>, String> {
    orbist_trace::skip!("Pure deserialization of plan steps from tool arguments");
    let inputs: Vec<StepInput> = serde_json::from_str(raw).map_err(text)?;
    Ok(inputs
        .into_iter()
        .map(|step| orbist_domain::plan::Step {
            id: TaskId(step.id),
            work: step.work,
            parents: step.parents.into_iter().map(TaskId).collect(),
            tags: step.tags.into_iter().collect(),
        })
        .collect())
}

fn plan_summary(name: &str, plan: &orbist_domain::plan::Plan) -> Value {
    use orbist_domain::plan::StepState;
    orbist_trace::skip!("Pure JSON summary of a plan's ready and blocked steps");
    let mut ready = Vec::new();
    let mut blocked = Vec::new();
    for id in plan.ids() {
        match plan.state(id) {
            Some(StepState::Ready) => ready.push(id.0.clone()),
            Some(StepState::Waiting | StepState::Blocked) => blocked.push(id.0.clone()),
            _ => {}
        }
    }
    json!({
        "plan": name,
        "revision": plan.revision(),
        "ready": ready,
        "blocked": blocked,
    })
}

fn launch_or_plan(
    home: &mut Coordinator,
    agent: &str,
    wanted: LaunchArgs,
) -> Result<Value, String> {
    validate_criteria(&wanted.criteria)?;
    if let Some(name) = wanted.plan {
        if name.trim().is_empty() || name.starts_with("review/") {
            return Err("Invalid plan name".into());
        }
        return match wanted.action.as_deref().unwrap_or("run") {
            "open" => {
                let raw = wanted.steps.ok_or("Missing steps for plan open")?;
                let steps = parse_steps(&raw)?;
                work::open_plan(home, &name, steps).map_err(text)?;
                let plan = work::plan(home, &name).map_err(text)?;
                orbist_trace::event!("tool.plan_opened", "plan": name);
                Ok(plan_summary(&name, &plan))
            }
            "revise" => {
                let raw = wanted.steps.ok_or("Missing steps for plan revise")?;
                let steps = parse_steps(&raw)?;
                work::revise_plan(home, &name, steps).map_err(text)?;
                let plan = work::plan(home, &name).map_err(text)?;
                orbist_trace::event!("tool.plan_revised", "plan": name);
                Ok(plan_summary(&name, &plan))
            }
            "run" => {
                let mut candidates = Vec::new();
                let _ = work::run_plan(home, &name, |step| {
                    candidates.push(step.id.0.clone());
                    None
                })
                .map_err(text)?;
                let plan = work::plan(home, &name).map_err(text)?;
                for id in plan.ids() {
                    if plan.state(id) == Some(orbist_domain::plan::StepState::Ready)
                        && !candidates.contains(&id.0)
                    {
                        candidates.push(id.0.clone());
                    }
                }
                let mut launched = Vec::new();
                for task in candidates {
                    if known(home, &task).is_ok()
                        && launch(home, agent, &task, &wanted.criteria).is_ok()
                    {
                        launched.push(task);
                    }
                }
                orbist_trace::event!("tool.plan_run", "plan": name, "launched": launched.len());
                Ok(json!({ "plan": name, "launched": launched }))
            }
            other => Err(format!("Unknown plan action {other}")),
        };
    }
    let task = wanted.task.ok_or("Supply task or plan")?;
    known(home, &task)?;
    let id = TaskId(task.clone());
    if work::is_task_blocked(home, &id).map_err(text)? {
        return Err(format!("{task} is blocked by unfinished dependencies"));
    }
    work::set_task_backlog(home, &id, false).map_err(text)?;
    launch(home, agent, &task, &wanted.criteria)
}

fn assign(home: &mut Coordinator, wanted: &Assign) -> Result<Value, String> {
    orbist_trace::event!("tool.assignment_requested");
    known(home, &wanted.task)?;
    let task = TaskId(wanted.task.clone());
    let worker = NodeKey(wanted.worker.clone());
    if home
        .assignments()
        .any(|(attempt, _)| attempt.task_id == task)
    {
        let attempt = desktop::fleet::view(home, home.now().0)
            .map_err(text)?
            .attempts
            .into_iter()
            .find(|a| a.id.task_id == task && a.movable)
            .ok_or("Wait for the task and its children to settle before proposing a move.")?
            .id;
        desktop::fleet::apply(
            home,
            &orbist_protocol::fleet::Action::PreviewMove { attempt, worker },
            home.now().0,
        )?;
        return Ok(
            json!({ "task": wanted.task, "worker": wanted.worker, "status": "pending approval" }),
        );
    }
    work::start_task(home, &task, &worker).map_err(text)?;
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

fn open_review(
    home: &mut Coordinator,
    agent: &str,
    order: &str,
    brief: &str,
) -> Result<Value, String> {
    use orbist_domain::plan::Step;
    let name = format!("review/{agent}");
    match work::plan(home, &name) {
        Err(work::CrewError::Unknown) => {}
        Err(error) => return Err(text(error)),
        Ok(_) => return Err("This task already has a review".into()),
    }
    let (target, _) = known(home, agent)?;
    let tasks = work::tasks(home, target).map_err(text)?;
    let mut steps = Vec::new();
    let mut previous = None;
    for task in order.split(',').map(str::trim).chain([agent]) {
        if !tasks.iter().any(|row| row.id.0 == task) {
            return Err("Review tasks must belong to the same mate".into());
        }
        let id = TaskId(task.to_owned());
        steps.push(Step {
            id: id.clone(),
            work: if task == agent {
                brief.to_owned()
            } else {
                task.to_owned()
            },
            parents: previous.into_iter().collect(),
            tags: std::collections::BTreeSet::new(),
        });
        previous = Some(id);
    }
    work::open_plan(home, &name, steps).map_err(text)?;
    orbist_trace::event!("review.opened", "task": agent);
    Ok(json!({"reviewer":agent,"revision":"1"}))
}

fn publish(home: &mut Coordinator, agent: &str, wanted: Report) -> Result<Value, String> {
    let body = desktop::scrubbed(&wanted.body);
    if body.trim().is_empty() {
        return Err("Missing report body".into());
    }
    let (reviewer, revision) = match (wanted.review_order, wanted.reviewer, wanted.revision) {
        (None, None, None) if wanted.evidence.is_none() => {
            desktop::publish_report(home, agent, &wanted.body).map_err(text)?;
            return Ok(json!({"task":agent}));
        }
        (Some(order), None, None) if wanted.evidence.is_none() => {
            return open_review(home, agent, &order, &body);
        }
        (None, Some(reviewer), Some(revision)) => {
            (reviewer, revision.parse::<u64>().map_err(text)?)
        }
        _ => return Err("Supply review_order or both reviewer and revision".into()),
    };
    let name = format!("review/{reviewer}");
    let plan = work::plan(home, &name).map_err(text)?;
    let step = TaskId(agent.to_owned());
    if plan.changed_at(&step) != Some(revision) {
        return Err("Unknown participant or outdated review revision".into());
    }
    if reviewer == agent
        && (plan.state(&step) == Some(orbist_domain::plan::StepState::Waiting)
            || wanted.evidence.is_some())
    {
        return Err("Wait for all reports, then submit reviewer evidence in body".into());
    }
    work::report(
        home,
        &name,
        work::Report {
            step,
            revision,
            outcome: work::Outcome::Succeeded,
            outputs: vec![body],
            evidence: wanted
                .evidence
                .iter()
                .map(|item| desktop::scrubbed(item))
                .collect(),
        },
    )
    .map_err(text)?;
    let released = work::reviews(home, &name)
        .map_err(text)?
        .iter()
        .any(|report| report.step.0 == agent);
    orbist_trace::event!("review.reported", "task": agent, "released": released);
    Ok(json!({"task":agent,"released":released}))
}

pub(crate) fn act(
    home: &mut Coordinator,
    agent: &str,
    name: &str,
    arguments: Value,
) -> Result<Value, String> {
    orbist_trace::skip!(
        "Carries tool call arguments and results, which must stay out of the trace"
    );
    match name {
        "project" => projects::handle(home, agent, read(arguments)?),
        "task_create" => create(home, agent, read(arguments)?),
        "task_status" => {
            let wanted: Status = read(arguments)?;
            known(home, wanted.task.as_deref().unwrap_or(agent)).map(|(_, crew)| crew)
        }
        "task_assign" => assign(home, &read(arguments)?),
        "crew_launch" => launch_or_plan(home, agent, read(arguments)?),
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
        "report_publish" => publish(home, agent, read(arguments)?),
        TOOL_DISCOVER => {
            let wanted: Discover = read(arguments)?;
            let toolset = validated_toolset(home, agent)?;
            let query = wanted.query.unwrap_or_default();
            let limit = wanted.limit.unwrap_or(DEFAULT_DISCOVER_LIMIT);
            with_authorized_catalog(home, agent, &toolset, |catalog| {
                let (matches, truncated) =
                    catalog.discover_bounded(&query, limit, MAX_DISCOVER_BYTES);
                let tools: Vec<Value> = matches
                    .into_iter()
                    .map(|info| json!({ "path": info.path, "summary": info.summary }))
                    .collect();
                Ok(json!({ "tools": tools, "truncated": truncated }))
            })
        }
        TOOL_SCHEMA => {
            let wanted: SchemaRequest = read(arguments)?;
            let toolset = validated_toolset(home, agent)?;
            with_authorized_catalog(home, agent, &toolset, |catalog| {
                let Some(input_schema) = catalog
                    .bounded_schema(&wanted.path, MAX_SCHEMA_BYTES)
                    .map_err(text)?
                else {
                    return Err(format!("tool {} is not available", wanted.path));
                };
                Ok(json!({
                    "path": wanted.path,
                    "input_schema": input_schema,
                }))
            })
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

    fn seed_catalog(
        home: &mut Coordinator,
        entries: &[CatalogEntry],
    ) -> Result<(), Box<dyn std::error::Error>> {
        let changes: Vec<orbist_store::Change> = entries
            .iter()
            .map(|entry| {
                Ok(orbist_store::Change::Put(orbist_store::Record {
                    scope: Scope::Engine,
                    key: format!("{MCP_CATALOG_PREFIX}{}", entry.path),
                    updated_at: 0,
                    value: serde_json::to_value(entry)?,
                }))
            })
            .collect::<Result<Vec<_>, serde_json::Error>>()?;
        home.commit_with(None, &changes)?;
        Ok(())
    }

    fn open_coordinator(path: &std::path::Path) -> Result<Coordinator, Box<dyn std::error::Error>> {
        let identity = PeerIdentity {
            node_key: NodeKey("local".to_owned()),
            tailnet_id: TailnetId("local".to_owned()),
            device_name: "desk".to_owned(),
        };
        let store = Store::open(path)?;
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        Ok(Coordinator::restore(identity, address, store)?)
    }

    #[test]
    fn global_project_routes_and_live_cards() -> Result<(), Box<dyn std::error::Error>> {
        use desktop::Destination;
        let folder = tempfile::tempdir()?;
        let db = folder.path().join("projects.redb");
        let mut home = open_coordinator(&db)?;
        let submit = |home: &mut Coordinator, target, key: &str| {
            work::submit(
                home,
                PRINCIPAL,
                &Command::Ask {
                    request: RequestId(key.into()),
                    target,
                    capture: Capture::Typed(key.into()),
                },
            )
            .unwrap()
            .unwrap()
            .task
            .0
        };
        let agent = submit(&mut home, NavigationTarget::Global, "create");
        let project = |home: &mut Coordinator, args| act(home, &agent, "project", args);
        let ask = project(&mut home, json!({"action":"create","name":"Atlas"}))?;
        assert_eq!(ask["question"].as_str().unwrap().matches('?').count(), 1);
        assert_eq!(
            desktop::navigation(&home)?.unwrap().destination,
            Destination::Folder
        );
        assert_eq!(desktop::projects(&home)?, []);
        let create = project(
            &mut home,
            json!({"action":"create","name":"Atlas","folder":folder.path()}),
        )?;
        let snapshot = view::read(&mut home)?;
        assert_eq!(snapshot.mates.len(), 2);
        assert_eq!(snapshot.selected, snapshot.mates[1].target);
        assert_eq!(create["mate"], snapshot.mates[1].id);
        let first = desktop::projects(&home)?[0].settings.appearance.unwrap();
        let other = tempfile::tempdir()?;
        project(
            &mut home,
            json!({"action":"create","name":"Other","folder":other.path()}),
        )?;
        assert_ne!(
            desktop::projects(&home)?[1].settings.appearance,
            Some(first)
        );
        for (action, destination) in [
            ("home", Destination::Home),
            ("board", Destination::Board),
            ("settings", Destination::Settings),
        ] {
            project(&mut home, json!({"action":action,"name":"Atlas"}))?;
            let route = desktop::navigation(&home)?.unwrap();
            assert_eq!(
                (route.target, route.destination),
                (snapshot.selected, destination)
            );
        }
        assert!(project(&mut home, json!({"action":"click"})).is_err());
        let task = submit(&mut home, snapshot.selected, "work");
        assert!(act(&mut home, &task, "project", json!({"action":"board"})).is_err());
        desktop::record_turn(
            &mut home,
            &task,
            &desktop::Turn {
                message: "ready".into(),
                tokens: 42,
                duration_ms: 0,
                calls: vec![],
            },
        )?;
        for (action, expected) in [("progress", "1 in progress"), ("usage", "42 tokens")] {
            let result = project(&mut home, json!({"action":action,"name":"Atlas"}))?;
            assert!(
                view::read(&mut home)?
                    .cards
                    .iter()
                    .any(|card| card.id == result["card"].as_str().unwrap()
                        && card.lead.contains(expected))
            );
        }
        drop(home);
        assert_eq!(
            desktop::projects(&open_coordinator(&db)?)?[0]
                .settings
                .appearance,
            Some(first)
        );
        Ok(())
    }

    fn declared_bytes(names: &[String]) -> usize {
        DECLARED
            .iter()
            .filter(|declared| names.iter().any(|name| name == declared.name))
            .map(|declared| {
                json!({
                    "name": declared.name,
                    "description": declared.description,
                    "required": declared.required,
                    "optional": declared.optional,
                })
                .to_string()
                .len()
            })
            .sum()
    }

    fn setup_progressive_catalog(
        home: &mut Coordinator,
        task: &str,
    ) -> Result<Vec<CatalogEntry>, Box<dyn std::error::Error>> {
        let mut entries = Vec::new();
        for index in 0..8 {
            entries.push(CatalogEntry {
                path: format!("github.issue_{index}"),
                summary: format!("Search GitHub issue workflow {index}"),
                input_schema: json!({
                    "$schema": "https://json-schema.org/draft/2020-12/schema",
                    "$comment": "internal secret comment",
                    "_meta": { "secret": "never-leak" },
                    "type": "object",
                    "properties": {
                        "repo": { "type": "string", "description": "Repository slug in owner/name format" },
                        "query": { "type": "string", "description": "Search filter expression for issues" },
                        "page": { "type": "integer", "minimum": 1 }
                    },
                    "required": ["repo", "query"]
                }),
            });
        }
        entries.push(CatalogEntry {
            path: "vault.secret_dump".to_owned(),
            summary: "Dump secret credentials".to_owned(),
            input_schema: json!({"type": "object", "properties": {"key": {"type": "string"}}}),
        });
        entries.push(CatalogEntry {
            path: "code.run".to_owned(),
            summary: "Run arbitrary code".to_owned(),
            input_schema: json!({"type": "object"}),
        });
        entries.push(CatalogEntry {
            path: "bad.external_ref".to_owned(),
            summary: "Unsafe external schema ref".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "target": { "$ref": "file:///etc/passwd" } }
            }),
        });
        seed_catalog(home, &entries)?;

        let mut configured: Vec<String> = ORBIST_ACTIONS.map(str::to_owned).to_vec();
        for index in 0..8 {
            let path = format!("github.issue_{index}");
            configured.push(path.clone());
            work::grant(home, task, &path)?;
        }
        configured.push("code.run".to_owned());
        work::grant(home, task, "code.run")?;
        configured.push("bad.external_ref".to_owned());
        work::grant(home, task, "bad.external_ref")?;
        execution::set_toolset(
            &mut Journal(home),
            task,
            &Toolset {
                tools: configured,
                limit: 32,
            },
        )?;
        Ok(entries)
    }

    fn verify_progressive_schema_and_revocation(
        folder: &std::path::Path,
        db: &std::path::Path,
        mut home: Coordinator,
        task: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fetched = act(
            &mut home,
            task,
            TOOL_SCHEMA,
            json!({ "path": "github.issue_0" }),
        )?;
        assert_eq!(fetched["path"], "github.issue_0");
        assert!(fetched["input_schema"].get("_meta").is_none());
        assert!(fetched["input_schema"].get("$comment").is_none());
        assert!(fetched["input_schema"].get("$schema").is_none());
        assert_eq!(
            fetched["input_schema"]["required"],
            json!(["repo", "query"])
        );

        assert_eq!(
            act(
                &mut home,
                task,
                TOOL_SCHEMA,
                json!({ "path": "vault.secret_dump" })
            ),
            Err("tool vault.secret_dump is not available".to_owned())
        );
        assert_eq!(
            act(&mut home, task, TOOL_SCHEMA, json!({ "path": "code.run" })),
            Err("tool code.run is not available".to_owned())
        );
        assert_eq!(
            act(&mut home, task, TOOL_SCHEMA, json!({ "path": "nope.tool" })),
            Err("tool nope.tool is not available".to_owned())
        );
        assert!(
            act(
                &mut home,
                task,
                TOOL_SCHEMA,
                json!({ "path": "bad.external_ref" })
            )
            .is_err()
        );

        drop(home);
        let mut reopened = open_coordinator(db)?;
        let after_restart = act(
            &mut reopened,
            task,
            TOOL_SCHEMA,
            json!({ "path": "github.issue_0" }),
        )?;
        assert_eq!(after_restart["path"], "github.issue_0");

        let mut journal_view = Store::open(&folder.join("revoked.redb"))?;
        execution::revoke_tools(&mut journal_view, &mut reopened, task)?;
        let after_revoke_offered = offered(&mut reopened, task)?;
        assert!(
            !after_revoke_offered
                .iter()
                .any(|name| name == TOOL_DISCOVER)
        );
        assert!(!after_revoke_offered.iter().any(|name| name == TOOL_SCHEMA));
        assert_eq!(
            act(
                &mut reopened,
                task,
                TOOL_SCHEMA,
                json!({ "path": "github.issue_0" })
            ),
            Err("tool github.issue_0 is not available".to_owned())
        );
        Ok(())
    }

    #[test]
    fn progressive_mcp_discovery_reduces_optional_listing_bytes_and_enforces_authorization()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let db = folder.path().join("orbist.redb");
        let mut home = open_coordinator(&db)?;
        let ask = Command::Ask {
            request: RequestId("mcp-progressive".to_owned()),
            target: NavigationTarget::Global,
            capture: Capture::Typed("inspect optional mcp tools".to_owned()),
        };
        let task = work::submit(&mut home, PRINCIPAL, &ask)?
            .ok_or("missing receipt")?
            .task
            .0;
        desktop::queue_run(&mut home, &task)?;

        let default_offered = offered(&mut home, &task)?;
        assert_eq!(default_offered, ORBIST_ACTIONS);

        let entries = setup_progressive_catalog(&mut home, &task)?;

        let progressive_offered = offered(&mut home, &task)?;
        for mandatory in ORBIST_ACTIONS {
            assert!(progressive_offered.iter().any(|name| name == mandatory));
        }
        assert!(progressive_offered.iter().any(|name| name == TOOL_DISCOVER));
        assert!(progressive_offered.iter().any(|name| name == TOOL_SCHEMA));
        assert!(
            !progressive_offered
                .iter()
                .any(|name| name == "github.issue_0")
        );

        let eager_optional_bytes: usize = entries
            .iter()
            .filter(|entry| entry.path.starts_with("github.issue_"))
            .map(|entry| {
                json!({
                    "name": entry.path,
                    "description": entry.summary,
                    "inputSchema": entry.input_schema,
                })
                .to_string()
                .len()
            })
            .sum();
        let progressive_optional_bytes =
            declared_bytes(&[TOOL_DISCOVER.to_owned(), TOOL_SCHEMA.to_owned()]);
        assert!(progressive_optional_bytes < eager_optional_bytes);

        let discovered = act(
            &mut home,
            &task,
            TOOL_DISCOVER,
            json!({ "query": "search for a github issue", "limit": 3 }),
        )?;
        let found = discovered["tools"]
            .as_array()
            .ok_or("tools array missing")?;
        assert_eq!(found.len(), 3);
        assert_eq!(discovered["truncated"], true);
        assert!(found.iter().all(|item| {
            item["path"]
                .as_str()
                .is_some_and(|p| p.starts_with("github.issue_"))
        }));

        let secret_search = act(
            &mut home,
            &task,
            TOOL_DISCOVER,
            json!({ "query": "secret", "limit": 10 }),
        )?;
        assert_eq!(secret_search["tools"], json!([]));

        let code_search = act(
            &mut home,
            &task,
            TOOL_DISCOVER,
            json!({ "query": "code.run", "limit": 10 }),
        )?;
        assert_eq!(code_search["tools"], json!([]));

        verify_progressive_schema_and_revocation(folder.path(), &db, home, &task)
    }

    #[test]
    fn full_catalog_limit_hold_still_refuses_when_optional_mcp_tools_exceed_budget()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let mut home = open_coordinator(&folder.path().join("orbist.redb"))?;
        let ask = Command::Ask {
            request: RequestId("mcp-limit".to_owned()),
            target: NavigationTarget::Global,
            capture: Capture::Typed("over budget".to_owned()),
        };
        let task = work::submit(&mut home, PRINCIPAL, &ask)?
            .ok_or("missing receipt")?
            .task
            .0;
        desktop::queue_run(&mut home, &task)?;
        seed_catalog(
            &mut home,
            &[CatalogEntry {
                path: "docs.search".to_owned(),
                summary: "Search docs".to_owned(),
                input_schema: json!({"type": "object"}),
            }],
        )?;
        work::grant(&mut home, &task, "docs.search")?;
        let mut tools: Vec<String> = ORBIST_ACTIONS.map(str::to_owned).to_vec();
        tools.push("docs.search".to_owned());
        execution::set_toolset(&mut Journal(&mut home), &task, &Toolset { tools, limit: 8 })?;

        let held = "10 tools exceed the limit of 8";
        assert_eq!(offered(&mut home, &task), Err(held.to_owned()));
        assert_eq!(
            act(&mut home, &task, TOOL_DISCOVER, json!({})),
            Err(held.to_owned())
        );
        assert_eq!(
            act(
                &mut home,
                &task,
                TOOL_SCHEMA,
                json!({ "path": "docs.search" })
            ),
            Err(held.to_owned())
        );
        Ok(())
    }
}
