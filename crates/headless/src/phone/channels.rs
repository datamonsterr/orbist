use std::collections::HashMap;

use super::{Service, serve};
use orbist_domain::projects::NavigationTarget;
use orbist_engine::desktop;
use orbist_fleet::Coordinator;
use orbist_protocol::{
    CardKind, CardView, CrewStatus, PhoneReply, PhoneRequest, PhoneTask, PhoneView, Photo,
};
use serde_json::{Value, json};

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
    let Some((head, tail)) = text.split_once(marker) else {
        return text;
    };
    let mut has_path = false;
    for line in tail.lines() {
        if line.is_empty() {
            continue;
        }
        let is_photo_path = (line.contains("phone/photos/") || line.contains("phone\\photos\\"))
            && (line.ends_with(".jpg") || line.ends_with(".png"));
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
    fn collect(home: &Coordinator, view: &PhoneView) -> Self {
        orbist_trace::skip!("Collects read-only metadata per project for phone views");
        let mut created_at = HashMap::new();
        let mut full_text = HashMap::new();
        for project in &view.projects {
            if let Ok(turns) = orbist_engine::work::history(home, project.target) {
                for turn in turns {
                    if let Some(ms) = turn.received_at_ms {
                        created_at.insert(turn.task.0.clone(), ms);
                    }
                    full_text.insert(turn.task.0, turn.text);
                }
            }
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
        Self {
            created_at,
            full_text,
            waiting_card,
            task_project,
        }
    }

    fn task_created_at(&self, row: &PhoneTask) -> u64 {
        orbist_trace::skip!("Pure lookup of task creation timestamp");
        self.created_at.get(&row.task).copied().unwrap_or(row.started)
    }

    fn task_goal(&self, row: &PhoneTask) -> String {
        orbist_trace::skip!("Pure lookup of sanitized task goal");
        self.full_text
            .get(&row.task)
            .map_or_else(|| strip_phone_photos(&row.title), |text| strip_phone_photos(text))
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
        CrewStatus::Queued => "open",
        CrewStatus::Working | CrewStatus::Asking | CrewStatus::Failed => "active",
        CrewStatus::Landed => "done",
    };
    let retry = matches!(row.status, CrewStatus::Failed | CrewStatus::Landed);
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
        CrewStatus::Queued => None,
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
            "blocked": row.status == CrewStatus::Asking,
            "held": false,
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
    let body = row
        .lead
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let title = match row.kind {
        CardKind::Question => "Question",
        CardKind::Approval => "Approval",
        CardKind::Outcome => "Outcome",
    };
    json!({"id":card_id(row),"taskId":row.task,"author":"firstmate","title":title,"body":format!("<p>{body}</p>"),"createdAt":0,"actions":[]})
}

fn scoped_project_id<'a>(view: &PhoneView, args: &'a [Value]) -> Result<Option<&'a str>, String> {
    orbist_trace::skip!("Validates optional projectId against current coordinator projects");
    let Some(first) = args.first() else {
        return Ok(None);
    };
    if first.is_null() {
        return Ok(None);
    }
    let obj = first.as_object().ok_or("invalid arguments")?;
    let Some(value) = obj.get("projectId") else {
        return Ok(None);
    };
    let id = value
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("invalid projectId")?;
    if !view.projects.iter().any(|p| p.id == id) {
        return Err("unknown project".into());
    }
    Ok(Some(id))
}

fn round_json(row: &PhoneTask, created_at: u64) -> Value {
    orbist_trace::skip!("Pure JSON projection of a conversation round");
    json!({
        "id": row.task,
        "kind": "message",
        "you": strip_phone_photos(&row.title),
        "reply": {"text": row.note},
        "at": created_at
    })
}

fn turn_json(row: &PhoneTask, created_at: u64) -> Value {
    orbist_trace::skip!("Pure JSON projection of a last-turn round");
    json!({
        "you": strip_phone_photos(&row.title),
        "sentAt": created_at,
        "reply": {"text": row.note}
    })
}

fn read(
    home: &Coordinator,
    view: &PhoneView,
    meta: &Meta,
    channel: &str,
    args: &[Value],
    host: &str,
) -> Result<Option<Value>, String> {
    orbist_trace::skip!("Read-only phone channel dispatch");
    let first = args.first().unwrap_or(&Value::Null);
    let project_row = |row: &PhoneTask, log: Option<Vec<Value>>| {
        task_with_meta(
            row,
            meta.task_created_at(row),
            (row.started > 0).then_some(row.started),
            &meta.task_goal(row),
            meta.waiting_card.get(&row.task).map(String::as_str),
            log,
        )
    };
    Ok(Some(match channel {
        "inf:tasks:board" => {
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
            json!({
                "seq": 0,
                "tasks": view.tasks.iter().map(|row| project_row(row, None)).collect::<Vec<_>>(),
                "projects": projects,
                "links": [],
                "moves": view.moves
            })
        }
        "inf:tasks:detail" => {
            let id = first
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("missing task")?;
            let row = view
                .tasks
                .iter()
                .find(|row| row.task == id)
                .ok_or("unknown task")?;
            let created_at = meta.task_created_at(row);
            let log = desktop::turns(home, &row.task)
                .map_err(|e| e.to_string())?
                .into_iter()
                .enumerate()
                .map(|(idx, turn)| {
                    json!({
                        "id": idx,
                        "at": created_at,
                        "kind": "note",
                        "text": turn.message
                    })
                })
                .collect();
            project_row(row, Some(log))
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
                return Ok(Some(json!([])));
            }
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
                .map(|row| project_row(row, None))
                .collect::<Vec<_>>();
            Value::Array(found)
        }
        "inf:tasks:crewmate" => {
            if args.is_empty() || args.len() > 2 {
                return Err("invalid crewmate arguments".into());
            }
            let id = first
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("missing task")?;
            let row = view
                .tasks
                .iter()
                .find(|row| row.task == id)
                .ok_or("unknown task")?;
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
            json!({
                "taskId": row.task,
                "earlier": 0,
                "lines": lines,
                "revision": format!("{}:{}", row.task, turns.len())
            })
        }
        "inf:tasks:crewmate:live" => {
            if args.len() != 1 {
                return Err("invalid crewmate live arguments".into());
            }
            let id = first
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("missing task")?;
            let row = view
                .tasks
                .iter()
                .find(|row| row.task == id)
                .ok_or("unknown task")?;
            let since = if row.status == CrewStatus::Working && row.started > 0 {
                json!(row.started)
            } else {
                Value::Null
            };
            json!({"text": row.note, "since": since})
        }
        "inf:cards:list" => Value::Array(view.cards.iter().map(card).collect()),
        "inf:cards:thread" => json!({"cardId": first, "messages": []}),
        "inf:cards:seen" | "inf:cards:seen-update" => json!({}),
        "inf:conversation:last-turn" => {
            let scope = scoped_project_id(view, args)?;
            let mut ordered: Vec<(u64, &PhoneTask)> = view
                .tasks
                .iter()
                .filter(|t| scope.is_none_or(|pid| t.project == pid))
                .map(|t| (meta.task_created_at(t), t))
                .collect();
            ordered.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.task.cmp(&a.1.task)));
            match ordered.first() {
                None => Value::Null,
                Some(&(at, newest)) => {
                    let mut val = turn_json(newest, at);
                    if let Some(&(prev_at, prev)) = ordered.get(1) {
                        val["previous"] = turn_json(prev, prev_at);
                    }
                    val
                }
            }
        }
        "inf:conversation:state" => {
            let scope = scoped_project_id(view, args)?;
            let busy = view
                .tasks
                .iter()
                .filter(|t| scope.is_none_or(|pid| t.project == pid))
                .any(|t| t.status == CrewStatus::Working);
            json!({"busy": busy})
        }
        "inf:conversation:thread" => {
            if args.len() != 1 {
                return Err("invalid thread arguments".into());
            }
            let obj = first.as_object().ok_or("invalid thread query")?;
            let scope = scoped_project_id(view, args)?;
            let limit = obj
                .get("limit")
                .and_then(Value::as_u64)
                .filter(|&n| (1..=200).contains(&n))
                .ok_or("invalid limit")? as usize;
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
            let mut ordered: Vec<(u64, &PhoneTask)> = view
                .tasks
                .iter()
                .filter(|t| scope.is_none_or(|pid| t.project == pid))
                .map(|t| (meta.task_created_at(t), t))
                .collect();
            ordered.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.task.cmp(&a.1.task)));
            if let Some((before_at, before_id)) = before {
                ordered.retain(|(at, row)| {
                    let at_f = *at as f64;
                    at_f < before_at || (at_f == before_at && row.task.as_str() < before_id)
                });
            }
            let more = ordered.len() > limit;
            let rounds = ordered
                .into_iter()
                .take(limit)
                .map(|(at, row)| round_json(row, at))
                .collect::<Vec<_>>();
            json!({"rounds": rounds, "more": more})
        }
        "inf:feed:recent" => Value::Array(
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
        ),
        "inf:app:first-run" => json!({"done": true, "gateOpen": false, "firstTurnAt": 1}),
        "inf:computers:presence" => json!([{"id": host, "name": "Orbist", "inReach": true}]),
        _ => return Ok(None),
    }))
}

fn message(view: &PhoneView, first: &Value, key: String) -> Result<PhoneRequest, String> {
    let text = first
        .as_str()
        .or_else(|| first["text"].as_str())
        .ok_or("missing text")?
        .trim();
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
    if !first["replaces"].is_null() || text.len() > 16384 || (text.is_empty() && photos.is_empty())
    {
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
            let row = view
                .tasks
                .iter()
                .find(|r| r.task == task)
                .ok_or("unknown task")?;
            if !matches!(row.status, CrewStatus::Working | CrewStatus::Asking) || row.started == 0 {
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
            let row = view
                .tasks
                .iter()
                .find(|r| r.task == task)
                .ok_or("unknown task")?;
            if row.status != CrewStatus::Working {
                return Err("task is not running".into());
            }
            PhoneRequest::Stop { key, task }
        }
        "inf:task:run"
            if args.len() == 2
                && matches!(second.as_str(), Some("continue-task" | "start-again")) =>
        {
            let row = view
                .tasks
                .iter()
                .find(|r| r.task == task)
                .ok_or("unknown task")?;
            if !matches!(row.status, CrewStatus::Failed | CrewStatus::Landed) {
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
    let request = if channel == "inf:devices:push" && args.len() == 1 {
        PhoneRequest::Push {
            registration: serde_json::from_value(first.clone()).map_err(|e| e.to_string())?,
        }
    } else {
        let project = first["focusedProjectId"].as_str().map(str::to_owned);
        let PhoneReply::View(view) = serve(home, service, pin, PhoneRequest::View { project })
        else {
            return Err("view unavailable".into());
        };
        let meta = Meta::collect(home, &view);
        let host = &service.door().ok_or("closed")?.pin;
        if let Some(value) = read(home, &view, &meta, channel, args, host)? {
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
