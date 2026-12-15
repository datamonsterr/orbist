use super::{Service, serve};
use orbist_domain::projects::NavigationTarget;
use orbist_fleet::Coordinator;
use orbist_protocol::{
    CardKind, CardView, CrewStatus, PhoneReply, PhoneRequest, PhoneTask, PhoneView, Photo,
};
use serde_json::{Value, json};

pub(super) fn task(row: &PhoneTask) -> Value {
    let status = match row.status {
        CrewStatus::Queued | CrewStatus::Failed => "open",
        CrewStatus::Working | CrewStatus::Asking => "active",
        CrewStatus::Landed => "done",
    };
    let retry = matches!(row.status, CrewStatus::Failed | CrewStatus::Landed);
    json!({
        "id":row.task, "key":row.task, "projectId":row.project, "kind":"work",
        "title":row.title, "goal":row.title, "status":status, "createdAt":row.started,
        "activity":if row.status==CrewStatus::Working {"working"}else{"idle"},
        "moves":{"start-task":{"ok":retry},"continue-task":{"ok":retry}},
        "flags":{"blocked":row.status==CrewStatus::Asking,"held":false,
                 "needsYou":row.status==CrewStatus::Asking,"ready":retry}
    })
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

fn read(view: &PhoneView, channel: &str, first: &Value, host: &str) -> Option<Value> {
    Some(match channel {
        "inf:tasks:board" => {
            let projects = view
                .projects
                .iter()
                .map(|p| json!({"id":p.id,"name":p.name}))
                .collect::<Vec<_>>();
            json!({
                "seq":0, "tasks":view.tasks.iter().map(task).collect::<Vec<_>>(),
                "projects":projects, "links":[], "moves":view.moves
            })
        }
        "inf:tasks:detail" => task(view.tasks.iter().find(|row| first == &row.task)?),
        "inf:cards:list" => Value::Array(view.cards.iter().map(card).collect()),
        "inf:cards:thread" => json!({"cardId":first,"messages":[]}),
        "inf:cards:seen" | "inf:cards:seen-update" => json!({}),
        "inf:conversation:last-turn" => view.tasks.iter().max_by_key(|t| t.started).map_or(
            Value::Null,
            |t| json!({"you":t.title,"sentAt":t.started,"reply":{"text":t.note}}),
        ),
        "inf:conversation:state" => {
            json!({"busy":view.tasks.iter().any(|t|t.status==CrewStatus::Working)})
        }
        "inf:conversation:thread" => {
            let rounds=view.tasks.iter().rev().map(|t|json!({
                "id":t.task,"kind":"message","you":t.title,"reply":{"text":t.note},"at":t.started
            })).collect::<Vec<_>>();
            json!({"rounds":rounds,"more":false})
        }
        "inf:feed:recent" => Value::Array(
            view.activity
                .iter()
                .rev()
                .take(50)
                .map(|turn| json!({"kind":"firstmate_note","text":turn.message,"at":0}))
                .collect(),
        ),
        "inf:app:first-run" => json!({"done":true,"gateOpen":false,"firstTurnAt":1}),
        "inf:computers:presence" => json!([{"id":host,"name":"Orbist","inReach":true}]),
        _ => return None,
    })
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
        "inf:task:steer" if args.len() == 2 => PhoneRequest::Steer {
            key,
            task,
            message: second
                .as_str()
                .filter(|s| !s.trim().is_empty() && s.len() <= 16384)
                .ok_or("invalid steer")?
                .into(),
        },
        "inf:task:interrupt" if args.len() == 1 => PhoneRequest::Stop { key, task },
        "inf:task:run"
            if args.len() == 2
                && matches!(
                    second.as_str(),
                    Some("start-task" | "continue-task" | "start-again")
                ) =>
        {
            PhoneRequest::Continue { key, task }
        }
        "inf:cards:reply" | "inf:cards:act" => {
            let held = view
                .cards
                .iter()
                .find(|c| card_id(c) == task)
                .ok_or("stale card")?;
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
        if let Some(value) = read(&view, channel, first, &service.door().ok_or("closed")?.pin) {
            return Ok(value);
        }
        write(&view, channel, args, key)?
    };
    match serve(home, service, pin, request) {
        PhoneReply::Done | PhoneReply::Accepted { .. } => Ok(json!({"ok":true})),
        PhoneReply::PushKept { kept } => Ok(json!({"kept":kept})),
        _ => Err("refused".into()),
    }
}
