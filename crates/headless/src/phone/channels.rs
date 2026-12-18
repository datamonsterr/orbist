use std::collections::HashMap;

use super::{Service, serve};
use orbist_domain::projects::NavigationTarget;
use orbist_engine::desktop;
use orbist_fleet::Coordinator;
use orbist_protocol::{
    CardKind, CardView, CrewStatus, PhoneDiagnostic, PhoneReply, PhoneRequest, PhoneTask,
    PhoneView, Photo,
};
use serde_json::{Value, json};

pub(super) const SERVED: &[&str] = &[
    "inf:app:first-run",
    "inf:automation:list",
    "inf:automation:pause-all",
    "inf:cards:act",
    "inf:cards:list",
    "inf:cards:reply",
    "inf:cards:seen",
    "inf:cards:seen-update",
    "inf:cards:thread",
    "inf:computers:presence",
    "inf:conversation:last-turn",
    "inf:conversation:state",
    "inf:conversation:thread",
    "inf:converse",
    "inf:devices:approve",
    "inf:devices:push",
    "inf:devices:revoke",
    "inf:devices:trust",
    "inf:feed:recent",
    "inf:integrations:check",
    "inf:integrations:list",
    "inf:task:interrupt",
    "inf:task:run",
    "inf:task:steer",
    "inf:tasks:board",
    "inf:tasks:crewmate",
    "inf:tasks:crewmate:live",
    "inf:tasks:detail",
    "inf:tasks:search",
];

fn project_key(id: &str) -> String {
    orbist_trace::skip!("Pure project key formatter");
    if id == "global" {
        return "global".to_owned();
    }
    if let Some(rest) = id.strip_prefix("project/") {
        return format!("p{rest}");
    }
    id.replace('/', "-")
}

fn task_key(project_id: &str, task_id: &str) -> String {
    orbist_trace::skip!("Pure task key formatter");
    format!("{}-{task_id}", project_key(project_id))
}

fn strip_phone_photos(text: &str) -> &str {
    orbist_trace::skip!("Pure text sanitizer for server-appended phone photo paths");
    let marker = "\n\nPhotos from the phone:\n";
    let Some((head, tail)) = text.rsplit_once(marker) else {
        return text;
    };
    let mut has_path = false;
    for line in tail.lines() {
        if line.is_empty() {
            continue;
        }
        let is_photo_path = (line.contains("phone/photos/") || line.contains("phone\\photos\\"))
            && std::path::Path::new(line).extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("png")
            });
        if !is_photo_path {
            return text;
        }
        has_path = true;
    }
    if has_path { head } else { text }
}

struct Meta {
    created_at: HashMap<String, u64>,
    full_text: HashMap<String, String>,
    waiting_card: HashMap<String, String>,
    task_project: HashMap<String, String>,
}

impl Meta {
    fn for_scope(
        home: &Coordinator,
        view: &PhoneView,
        scope: Option<&str>,
    ) -> Result<Self, String> {
        orbist_trace::skip!("Collects read-only metadata for scoped projects in one pass");
        let targets: Vec<NavigationTarget> = view
            .projects
            .iter()
            .filter(|project| scope.is_none_or(|id| project.id == id))
            .map(|project| project.target)
            .collect();
        let mut created_at = HashMap::new();
        let mut full_text = HashMap::new();
        for turn in orbist_engine::work::turns_for_targets(home, &targets)
            .map_err(|error| error.to_string())?
        {
            if let Some(ms) = turn.received_at_ms {
                created_at.insert(turn.task.0.clone(), ms);
            }
            full_text.insert(turn.task.0, turn.text);
        }
        let mut waiting_card = HashMap::new();
        for card in &view.cards {
            if matches!(card.kind, CardKind::Question | CardKind::Approval) {
                waiting_card.insert(card.task.clone(), card_id(card));
            }
        }
        let task_project = view
            .tasks
            .iter()
            .map(|row| (row.task.clone(), row.project.clone()))
            .collect();
        Ok(Self {
            created_at,
            full_text,
            waiting_card,
            task_project,
        })
    }

    fn for_task(home: &Coordinator, view: &PhoneView, task_id: &str) -> Result<Self, String> {
        orbist_trace::skip!("Collects read-only metadata for a single task's project");
        let project = view
            .tasks
            .iter()
            .find(|row| row.task == task_id)
            .map(|row| row.project.as_str());
        Self::for_scope(home, view, project)
    }

    fn task_created_at(&self, row: &PhoneTask) -> u64 {
        orbist_trace::skip!("Pure lookup of task creation timestamp");
        self.created_at.get(&row.task).copied().unwrap_or(0)
    }

    fn task_goal(&self, row: &PhoneTask) -> String {
        orbist_trace::skip!("Pure lookup of sanitized task goal");
        self.full_text
            .get(&row.task)
            .map_or_else(
                || strip_phone_photos(&row.title),
                |text| strip_phone_photos(text),
            )
            .to_owned()
    }
}

fn task_with_meta(
    row: &PhoneTask,
    created_at: u64,
    started_at: Option<u64>,
    goal: &str,
    waiting_card_id: Option<&str>,
    activity_log: Option<Vec<Value>>,
) -> Value {
    orbist_trace::skip!("Pure JSON projection of a phone task");
    let status = match row.status {
        CrewStatus::Queued | CrewStatus::Blocked => "open",
        CrewStatus::Working | CrewStatus::Asking | CrewStatus::Failed => "active",
        CrewStatus::Landed => "done",
    };
    let retry = row.status == CrewStatus::Failed;
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), json!(row.task));
    obj.insert("key".into(), json!(task_key(&row.project, &row.task)));
    obj.insert("projectId".into(), json!(row.project));
    obj.insert("kind".into(), json!("work"));
    obj.insert("title".into(), json!(strip_phone_photos(&row.title)));
    obj.insert("goal".into(), json!(goal));
    obj.insert("status".into(), json!(status));
    obj.insert("createdAt".into(), json!(created_at));
    if let Some(started) = started_at {
        obj.insert("startedAt".into(), json!(started));
    }
    let activity = match row.status {
        CrewStatus::Queued | CrewStatus::Blocked => None,
        CrewStatus::Working => Some("running"),
        CrewStatus::Asking | CrewStatus::Landed => Some("idle"),
        CrewStatus::Failed => Some("interrupted"),
    };
    if let Some(activity) = activity {
        obj.insert("activity".into(), json!(activity));
    }
    obj.insert("blockedBy".into(), json!([]));
    if let Some(card_id) = waiting_card_id {
        obj.insert("waitingCardId".into(), json!(card_id));
    }
    obj.insert(
        "moves".into(),
        json!({"start-task":{"ok":false},"continue-task":{"ok":retry}}),
    );
    obj.insert(
        "flags".into(),
        json!({
            "blocked": matches!(row.status, CrewStatus::Asking | CrewStatus::Blocked),
            "held": row.status == CrewStatus::Blocked,
            "needsYou": row.status == CrewStatus::Asking,
            "ready": retry
        }),
    );
    if row.status == CrewStatus::Landed && !row.note.is_empty() {
        obj.insert("outcomeSummary".into(), json!(row.note));
    }
    if row.status == CrewStatus::Failed && !row.note.is_empty() {
        obj.insert("problem".into(), json!(row.note));
    }
    if let Some(log) = activity_log {
        obj.insert("activityLog".into(), Value::Array(log));
    }
    Value::Object(obj)
}

#[cfg(test)]
pub(super) fn task(row: &PhoneTask) -> Value {
    orbist_trace::skip!("Pure JSON projection of a phone task fixture");
    task_with_meta(
        row,
        row.started,
        (row.started > 0).then_some(row.started),
        strip_phone_photos(&row.title),
        None,
        None,
    )
}

pub(super) fn card_id(card: &CardView) -> String {
    if card.kind == CardKind::Outcome {
        card.id.clone()
    } else {
        format!("{}-{}", card.id, super::hashed(&card.update))
    }
}

fn card(row: &CardView) -> Value {
    orbist_trace::skip!("Read-only escaped phone card projection");
    let body = row
        .lead
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let title = match row.kind {
        CardKind::Question => "Question",
        CardKind::Approval => "Approval",
        CardKind::Outcome => "Outcome",
        CardKind::Merge => "Merge",
        CardKind::Evidence => "Evidence",
        CardKind::Attention => "Attention",
        CardKind::Consent => "Consent",
        CardKind::WhatsNew => "What’s New",
        CardKind::Drift => "Drift",
        CardKind::Unknown => "Note",
    };
    json!({"id":card_id(row),"taskId":row.task,"author":"firstmate","title":title,"body":format!("<p>{body}</p>"),"createdAt":0,"actions":[]})
}

enum ProjectScope<'a> {
    All,
    Project(&'a str),
    Missing,
}

fn scoped_project_id<'a>(view: &PhoneView, args: &'a [Value]) -> Result<ProjectScope<'a>, String> {
    orbist_trace::skip!("Validates optional projectId against current coordinator projects");
    let Some(first) = args.first() else {
        return Ok(ProjectScope::All);
    };
    if first.is_null() {
        return Ok(ProjectScope::All);
    }
    let obj = first.as_object().ok_or("invalid arguments")?;
    let Some(value) = obj.get("projectId") else {
        return Ok(ProjectScope::All);
    };
    let id = value
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("invalid projectId")?;
    if !view.projects.iter().any(|p| p.id == id) {
        return Ok(ProjectScope::Missing);
    }
    Ok(ProjectScope::Project(id))
}

fn round_json(row: &PhoneTask, goal: &str, created_at: u64) -> Value {
    orbist_trace::skip!("Pure JSON projection of a conversation round");
    json!({
        "id": row.task,
        "kind": "message",
        "you": goal,
        "reply": {"text": row.note},
        "at": created_at
    })
}

fn turn_json(row: &PhoneTask, goal: &str, created_at: u64) -> Value {
    orbist_trace::skip!("Pure JSON projection of a last-turn round");
    json!({
        "you": goal,
        "sentAt": created_at,
        "reply": {"text": row.note}
    })
}

fn project_row(row: &PhoneTask, meta: &Meta, log: Option<Vec<Value>>) -> Value {
    orbist_trace::skip!("Pure JSON projection of a phone task with collected metadata");
    task_with_meta(
        row,
        meta.task_created_at(row),
        (row.started > 0).then_some(row.started),
        &meta.task_goal(row),
        meta.waiting_card.get(&row.task).map(String::as_str),
        log,
    )
}

#[allow(clippy::cast_precision_loss, clippy::float_cmp)]
fn retain_before(ordered: &mut Vec<(u64, &PhoneTask)>, before_at: f64, before_id: &str) {
    orbist_trace::skip!("Pure cursor filter for conversation pagination");
    ordered.retain(|(at, row)| {
        let at_f = *at as f64;
        at_f < before_at || (at_f == before_at && row.task.as_str() < before_id)
    });
}

fn read_conversation(
    home: &Coordinator,
    view: &PhoneView,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    orbist_trace::skip!("Read-only conversation channel dispatch");
    let first = args.first().unwrap_or(&Value::Null);
    match channel {
        "inf:conversation:last-turn" => {
            let scope = match scoped_project_id(view, args)? {
                ProjectScope::All => None,
                ProjectScope::Project(id) => Some(id),
                ProjectScope::Missing => return Ok(Value::Null),
            };
            let meta = Meta::for_scope(home, view, scope)?;
            let mut ordered: Vec<(u64, &PhoneTask)> = view
                .tasks
                .iter()
                .filter(|t| scope.is_none_or(|pid| t.project == pid))
                .map(|t| (meta.task_created_at(t), t))
                .collect();
            ordered.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.task.cmp(&a.1.task)));
            Ok(match ordered.first() {
                None => Value::Null,
                Some(&(at, newest)) => {
                    let mut val = turn_json(newest, &meta.task_goal(newest), at);
                    if let Some(&(prev_at, prev)) = ordered.get(1) {
                        val["previous"] = turn_json(prev, &meta.task_goal(prev), prev_at);
                    }
                    val
                }
            })
        }
        "inf:conversation:state" => {
            let scope = match scoped_project_id(view, args)? {
                ProjectScope::All => None,
                ProjectScope::Project(id) => Some(id),
                ProjectScope::Missing => return Ok(json!({"busy": false})),
            };
            let busy = view
                .tasks
                .iter()
                .filter(|t| scope.is_none_or(|pid| t.project == pid))
                .any(|t| t.status == CrewStatus::Working);
            Ok(json!({"busy": busy}))
        }
        "inf:conversation:thread" => {
            if args.len() != 1 {
                return Err("invalid thread arguments".into());
            }
            let obj = first.as_object().ok_or("invalid thread query")?;
            let scope = match scoped_project_id(view, args)? {
                ProjectScope::All => None,
                ProjectScope::Project(id) => Some(id),
                ProjectScope::Missing => return Err("unknown project".into()),
            };
            let limit = usize::try_from(
                obj.get("limit")
                    .and_then(Value::as_u64)
                    .filter(|&n| (1..=200).contains(&n))
                    .ok_or("invalid limit")?,
            )
            .map_err(|_| "invalid limit")?;
            let before = match obj.get("before") {
                None => None,
                Some(b) => {
                    let b_obj = b.as_object().ok_or("invalid before cursor")?;
                    let at = b_obj
                        .get("at")
                        .and_then(Value::as_f64)
                        .filter(|at| at.is_finite() && *at >= 0.0)
                        .ok_or("invalid before.at")?;
                    let id = b_obj
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        .ok_or("invalid before.id")?;
                    Some((at, id))
                }
            };
            let meta = Meta::for_scope(home, view, scope)?;
            let mut ordered: Vec<(u64, &PhoneTask)> = view
                .tasks
                .iter()
                .filter(|t| scope.is_none_or(|pid| t.project == pid))
                .map(|t| (meta.task_created_at(t), t))
                .collect();
            ordered.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.task.cmp(&a.1.task)));
            if let Some((before_at, before_id)) = before {
                retain_before(&mut ordered, before_at, before_id);
            }
            let more = ordered.len() > limit;
            let rounds = ordered
                .into_iter()
                .take(limit)
                .map(|(at, row)| round_json(row, &meta.task_goal(row), at))
                .collect::<Vec<_>>();
            Ok(json!({"rounds": rounds, "more": more}))
        }
        _ => unreachable!(),
    }
}

fn find_task<'a>(view: &'a PhoneView, first: &Value) -> Result<&'a PhoneTask, String> {
    orbist_trace::skip!("Pure task lookup by id for phone task reads");
    let id = first
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("missing task")?;
    view.tasks
        .iter()
        .find(|row| row.task == id)
        .ok_or_else(|| "unknown task".into())
}

#[allow(clippy::too_many_lines)]
fn read_task(
    home: &Coordinator,
    view: &PhoneView,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    orbist_trace::skip!("Read-only task channel dispatch");
    let first = args.first().unwrap_or(&Value::Null);
    match channel {
        "inf:tasks:board" => {
            let meta = Meta::for_scope(home, view, None)?;
            let projects = view
                .projects
                .iter()
                .map(|p| {
                    if p.id == "global" {
                        json!({"id": p.id, "key": project_key(&p.id), "name": p.name})
                    } else {
                        json!({"id": p.id, "key": project_key(&p.id), "name": p.name, "repo": {"name": p.name}})
                    }
                })
                .collect::<Vec<_>>();
            Ok(json!({
                "seq": 0,
                "tasks": view.tasks.iter().map(|row| project_row(row, &meta, None)).collect::<Vec<_>>(),
                "projects": projects,
                "links": [],
                "moves": view.moves
            }))
        }
        "inf:tasks:detail" => {
            let row = find_task(view, first)?;
            let meta = Meta::for_task(home, view, &row.task)?;
            let log = desktop::turns(home, &row.task)
                .map_err(|e| e.to_string())?
                .into_iter()
                .enumerate()
                .map(|(idx, turn)| {
                    json!({
                        "id": idx,
                        "at": 0,
                        "kind": "note",
                        "text": turn.message
                    })
                })
                .collect();
            Ok(project_row(row, &meta, Some(log)))
        }
        "inf:tasks:search" => {
            if args.len() != 1 {
                return Err("invalid search arguments".into());
            }
            let query = first.as_str().ok_or("invalid search query")?;
            if query.encode_utf16().count() > 200 {
                return Err("search query too long".into());
            }
            let needle = query.trim().to_lowercase();
            if needle.is_empty() {
                return Ok(json!([]));
            }
            let meta = Meta::for_scope(home, view, None)?;
            let found = view
                .tasks
                .iter()
                .filter(|row| {
                    let key = task_key(&row.project, &row.task).to_lowercase();
                    let title = strip_phone_photos(&row.title).to_lowercase();
                    let goal = meta.task_goal(row).to_lowercase();
                    row.task.to_lowercase().contains(&needle)
                        || key.contains(&needle)
                        || title.contains(&needle)
                        || goal.contains(&needle)
                        || row.note.to_lowercase().contains(&needle)
                })
                .map(|row| project_row(row, &meta, None))
                .collect::<Vec<_>>();
            Ok(Value::Array(found))
        }
        "inf:tasks:crewmate" => {
            if args.is_empty() || args.len() > 2 {
                return Err("invalid crewmate arguments".into());
            }
            let row = find_task(view, first)?;
            let meta = Meta::for_task(home, view, &row.task)?;
            let turns = desktop::turns(home, &row.task).map_err(|e| e.to_string())?;
            let mut lines = vec![json!({
                "id": "brief",
                "kind": "brief",
                "text": meta.task_goal(row)
            })];
            for (idx, turn) in turns.iter().enumerate() {
                lines.push(json!({
                    "id": format!("turn-{idx}"),
                    "kind": "said",
                    "text": turn.message
                }));
            }
            Ok(json!({
                "taskId": row.task,
                "earlier": 0,
                "lines": lines,
                "revision": format!("{}:{}", row.task, turns.len())
            }))
        }
        "inf:tasks:crewmate:live" => {
            if args.len() != 1 {
                return Err("invalid crewmate live arguments".into());
            }
            let row = find_task(view, first)?;
            let since = if row.status == CrewStatus::Working && row.started > 0 {
                json!(row.started)
            } else {
                Value::Null
            };
            Ok(json!({"text": row.note, "since": since}))
        }
        _ => unreachable!(),
    }
}

fn read(
    home: &Coordinator,
    view: &PhoneView,
    channel: &str,
    args: &[Value],
    host: &str,
) -> Result<Option<Value>, String> {
    orbist_trace::skip!("Read-only phone channel dispatch");
    let first = args.first().unwrap_or(&Value::Null);
    Ok(Some(match channel {
        "inf:automation:list" if args.is_empty() => {
            let paused = orbist_engine::work::all_paused(home).map_err(|e| e.to_string())?;
            let mut rows = Vec::new();
            for rule in desktop::rules(home).map_err(|e| e.to_string())? {
                let held = home
                    .lookup(
                        orbist_store::Scope::Engine,
                        &format!("desktop/rule-paused/{}", rule.id),
                    )
                    .map_err(|e| e.to_string())?
                    .is_some_and(|r| r.value == true);
                let state = if rule.approved.is_none() {
                    "draft"
                } else if paused || held {
                    "paused"
                } else {
                    "enabled"
                };
                rows.push(json!({"id":rule.id.to_string(),"name":rule.name,"when":rule.when,"state":state,"spec":{"kind":"every","minutes":rule.minutes},"nextFire":null}));
            }
            json!({"rules":rows,"paused":paused})
        }
        "inf:integrations:list" | "inf:integrations:check" => {
            let rows = desktop::integrations(home).map_err(|e| e.to_string())?;
            if channel == "inf:integrations:check"
                && (args.len() != 1
                    || !rows
                        .iter()
                        .any(|r| first.as_str() == Some(r.integration.name.as_str())))
            {
                return Err("unknown integration".into());
            }
            let statuses =
                orbist_engine::work::integration_statuses(home).map_err(|e| e.to_string())?;
            let list = rows
                .into_iter()
                .map(|r| {
                    let name = r.integration.name;
                    let health = if r.enabled {
                        statuses.iter().find(|s| s.name == name).map_or_else(
                            || "unknown".to_owned(),
                            |s| format!("{:?}", s.health).to_lowercase(),
                        )
                    } else {
                        "disabled".to_owned()
                    };
                    json!({"id":name,"kind":name,"health":health})
                })
                .collect::<Vec<_>>();
            json!({"integrations":list})
        }
        "inf:tasks:board"
        | "inf:tasks:detail"
        | "inf:tasks:search"
        | "inf:tasks:crewmate"
        | "inf:tasks:crewmate:live" => read_task(home, view, channel, args)?,
        "inf:cards:list" => Value::Array(view.cards.iter().map(card).collect()),
        "inf:cards:thread" => json!({"cardId": first, "messages": []}),
        "inf:cards:seen" | "inf:cards:seen-update" => json!({}),
        "inf:conversation:last-turn" | "inf:conversation:state" | "inf:conversation:thread" => {
            read_conversation(home, view, channel, args)?
        }
        "inf:feed:recent" => {
            let meta = Meta::for_scope(home, view, None)?;
            Value::Array(
                view.activity
                    .iter()
                    .rev()
                    .take(50)
                    .map(|turn| {
                        let tkey = meta
                            .task_project
                            .get(&turn.task)
                            .map(|pid| task_key(pid, &turn.task));
                        let at = meta.created_at.get(&turn.task).copied().unwrap_or(0);
                        json!({
                            "kind": "firstmate_note",
                            "taskKey": tkey,
                            "text": turn.message,
                            "at": at
                        })
                    })
                    .collect(),
            )
        }
        "inf:app:first-run" => json!({"done": true, "gateOpen": false, "firstTurnAt": 1}),
        "inf:computers:presence" => json!([{"id": host, "name": "Orbist", "inReach": true}]),
        _ => return Ok(None),
    }))
}

fn message(view: &PhoneView, first: &Value, key: String) -> Result<PhoneRequest, String> {
    orbist_trace::skip!("Service traces validated asks without their contents");
    let text = first
        .as_str()
        .or_else(|| first["text"].as_str())
        .ok_or("missing text")?;
    if !orbist_mobile::fits_composer(text) {
        return Err("Message exceeds 20,000 UTF-16 units".into());
    }
    let text = text.trim();
    let photos: Vec<Photo> = match first.get("images") {
        Some(Value::Array(images)) if images.len() <= super::PHOTOS => images
            .iter()
            .map(|image| {
                Ok(Photo {
                    data: image["data"].as_str().ok_or("missing image")?.to_owned(),
                })
            })
            .collect::<Result<_, String>>()?,
        None => vec![],
        _ => return Err("invalid images".into()),
    };
    if !first["replaces"].is_null() || (text.is_empty() && photos.is_empty()) {
        return Err("invalid message".into());
    }
    let target = match first.get("focusedProjectId") {
        None => NavigationTarget::Global,
        Some(id) => {
            view.projects
                .iter()
                .find(|p| id == &p.id)
                .ok_or("unknown project")?
                .target
        }
    };
    Ok(PhoneRequest::Message {
        key,
        target,
        text: text.to_owned(),
        photos,
    })
}

fn task_row<'a>(view: &'a PhoneView, task: &str) -> Result<&'a PhoneTask, String> {
    orbist_trace::skip!("Pure lookup of a task row in the phone view");
    view.tasks
        .iter()
        .find(|r| r.task == task)
        .ok_or_else(|| "unknown task".to_owned())
}

fn write(
    view: &PhoneView,
    channel: &str,
    args: &[Value],
    fallback: String,
) -> Result<PhoneRequest, String> {
    orbist_trace::skip!("Validated phone writes are traced by serve through service.request");
    let first = args.first().ok_or("missing arguments")?;
    let submission = match channel {
        "inf:cards:act" => args.get(4),
        "inf:cards:reply" => args.get(2),
        _ => None,
    };
    let key = match first.get("key").or_else(|| submission?.get("id")) {
        Some(value) => {
            let id = value
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 128)
                .ok_or("invalid key")?;
            super::hashed(id)
        }
        None => fallback,
    };
    if channel == "inf:converse" && args.len() == 1 {
        return message(view, first, key);
    }
    let task = first.as_str().ok_or("missing task")?.to_owned();
    let second = args.get(1).unwrap_or(&Value::Null);
    Ok(match channel {
        "inf:task:steer" if args.len() == 2 => {
            let row = task_row(view, &task)?;
            if row.status != CrewStatus::Working || row.started == 0 {
                return Err("task is not active".into());
            }
            PhoneRequest::Steer {
                key,
                task,
                message: second
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= 16384)
                    .ok_or("invalid steer")?
                    .into(),
            }
        }
        "inf:task:interrupt" if args.len() == 1 => {
            let row = task_row(view, &task)?;
            if row.status != CrewStatus::Working || row.started == 0 {
                return Err("task is not running".into());
            }
            PhoneRequest::Stop { key, task }
        }
        "inf:task:run"
            if args.len() == 2
                && matches!(
                    second.as_str(),
                    Some("start-task" | "continue-task" | "start-again")
                ) =>
        {
            let row = task_row(view, &task)?;
            if row.status != CrewStatus::Failed {
                return Err("task cannot continue".into());
            }
            PhoneRequest::Continue { key, task }
        }
        "inf:cards:reply" | "inf:cards:act" => {
            let held = view
                .cards
                .iter()
                .find(|c| card_id(c) == task)
                .ok_or("stale card")?;
            if held.kind == CardKind::Unknown {
                return Err("unsupported card".into());
            }
            if held.kind == CardKind::Approval {
                return Err("approvals are desktop-only".into());
            }
            let answer = second
                .as_str()
                .or_else(|| second["text"].as_str())
                .filter(|s| !s.trim().is_empty() && s.len() <= 16384)
                .ok_or("invalid answer")?
                .to_owned();
            if held.kind == CardKind::Question {
                PhoneRequest::Answer {
                    key,
                    task: held.task.clone(),
                    question: held.update.clone(),
                    answer,
                }
            } else {
                PhoneRequest::Decide {
                    key,
                    card: held.id.clone(),
                    update: held.update.clone(),
                    answer,
                }
            }
        }
        _ => return Err("unsupported".into()),
    })
}

pub(super) fn invoke(
    home: &mut Coordinator,
    service: &mut Service,
    pin: &str,
    channel: &str,
    args: &[Value],
    key: String,
) -> Result<Value, String> {
    orbist_trace::skip!("serve traces phone writes and skips read-only phone views");
    let first = args.first().unwrap_or(&Value::Null);
    if matches!(
        channel,
        "inf:devices:trust" | "inf:devices:approve" | "inf:devices:revoke"
    ) {
        let phone = super::phone(home, pin)
            .map_err(|e| e.to_string())?
            .ok_or("removed")?;
        return service.phone_devices(home, &phone, channel, args);
    }
    let request = if channel == "inf:devices:push" && args.len() == 1 {
        PhoneRequest::Push {
            registration: serde_json::from_value(first.clone()).map_err(|e| e.to_string())?,
        }
    } else if channel == "inf:settings:sharing:phone" && args.len() == 1 {
        let name = first["name"]
            .as_str()
            .ok_or("missing diagnostic event name")?
            .to_owned();
        let device = first["data"]["device"]
            .as_str()
            .ok_or("missing diagnostic device")?
            .to_owned();
        let level = first["data"]["level"].as_str().map(str::to_owned);
        let version = first["version"]
            .as_str()
            .ok_or("missing diagnostic version")?
            .to_owned();
        let at = first["at"].as_u64().ok_or("missing diagnostic timestamp")?;
        PhoneRequest::Diagnostic {
            event: PhoneDiagnostic {
                name,
                device,
                level,
                version,
                at,
            },
        }
    } else {
        let project = first["focusedProjectId"].as_str().map(str::to_owned);
        let PhoneReply::View(view) = serve(home, service, pin, PhoneRequest::View { project })
        else {
            return Err("view unavailable".into());
        };
        if channel == "inf:automation:pause-all" {
            let phone = super::phone(home, pin)
                .map_err(|e| e.to_string())?
                .ok_or("removed")?;
            let id = match args {
                [] => key.as_str(),
                [item] => item["key"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 128)
                    .ok_or("invalid key")?,
                _ => return Err("invalid arguments".into()),
            };
            let receipt = format!(
                "phone/pause/{}/{}",
                super::pairing_id(pin, &phone.grant),
                super::hashed(id)
            );
            orbist_engine::work::pause_once(home, &receipt).map_err(|e| e.to_string())?;
            return Ok(json!({"ok":true}));
        }
        let host = &service.door().ok_or("closed")?.pin;
        if let Some(value) = read(home, &view, channel, args, host)? {
            return Ok(value);
        }
        write(&view, channel, args, key)?
    };
    match serve(home, service, pin, request) {
        PhoneReply::Done | PhoneReply::Accepted { .. } => Ok(json!({"ok": true})),
        PhoneReply::PushKept { kept } => Ok(json!({"kept": kept})),
        _ => Err("refused".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbist_protocol::PhoneProject;
    use orbist_store::{Change, Record, Scope};

    #[test]
    fn unknown_card_is_an_escaped_note_without_actions() {
        let row = serde_json::from_value(json!({
            "id":"c", "task":"t", "kind":"future", "lead":"<test>", "update":"u"
        }))
        .unwrap();
        let note = card(&row);
        assert_eq!(note["title"], "Note");
        assert_eq!(note["body"], "<p>&lt;test&gt;</p>");
        assert_eq!(note["actions"], json!([]));
    }

    #[test]
    fn meta_for_scope_propagates_corrupt_turn_error() {
        let dir = tempfile::tempdir().unwrap();
        let (mut home, _) = crate::service::tests::open(dir.path());
        home.commit_with(
            None,
            &[Change::Put(Record {
                scope: Scope::Engine,
                key: "turn/global/corrupt".to_owned(),
                updated_at: 1,
                value: Value::String("not-a-turn".to_owned()),
            })],
        )
        .unwrap();
        let view = PhoneView {
            projects: vec![PhoneProject {
                id: "global".to_owned(),
                name: "Global".to_owned(),
                target: NavigationTarget::Global,
            }],
            cards: Vec::new(),
            tasks: Vec::new(),
            activity: Vec::new(),
            moves: Vec::new(),
            pinned_notes: Vec::new(),
        };
        assert!(
            read(&home, &view, "inf:tasks:board", &[], "host").is_err(),
            "Meta::for_scope must propagate corrupt turn records instead of swallowing errors"
        );
    }

    #[test]
    fn working_task_without_started_refuses_stop_and_steer() {
        let view = PhoneView {
            projects: Vec::new(),
            cards: Vec::new(),
            tasks: vec![PhoneTask {
                task: "t1".to_owned(),
                project: "global".to_owned(),
                title: "Working unstarted".to_owned(),
                started: 0,
                status: CrewStatus::Working,
                note: String::new(),
            }],
            activity: Vec::new(),
            moves: Vec::new(),
            pinned_notes: Vec::new(),
        };
        assert!(
            write(&view, "inf:task:interrupt", &[json!("t1")], "k1".into()).is_err(),
            "Stop must refuse Working task with started == 0"
        );
        assert!(
            write(
                &view,
                "inf:task:steer",
                &[json!("t1"), json!("nudge")],
                "k2".into()
            )
            .is_err(),
            "Steer must refuse Working task with started == 0"
        );
    }
}
