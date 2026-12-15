use super::cloud::Caller;
use orbist_protocol::{Command, LocalReply as Reply, LocalRequest as Request, cloud::Action};
use orbist_system1::HookResult;
use orbist_trace::event;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
pub(crate) struct Pending {
    operation: &'static str,
    id: u64,
    started: Instant,
}

fn operation(request: &Request) -> Option<&'static str> {
    match request {
        Request::Submit(Command::SaveDraft { .. })
        | Request::CloudStatus(..)
        | Request::SyncConflicts(..)
        | Request::DeviceHealth(..)
        | Request::DeviceHistory(..)
        | Request::ReadSystem1 { .. }
        | Request::View
        | Request::Watch
        | Request::Records { .. }
        | Request::Tools { .. } => None,
        _ => Some(request.into()),
    }
}

fn desktop_request(value: &str) -> Option<&str> {
    let (start, counter) = value.strip_prefix("desktop-")?.split_once('-')?;
    start.parse::<u128>().ok()?;
    counter.parse::<u64>().ok()?;
    Some(value)
}

pub(crate) fn begin(caller: &Caller, request: &Request) -> Option<Pending> {
    if !orbist_trace::enabled() {
        return None;
    }
    let request = match request {
        Request::Keyed { request, .. } => request.as_ref(),
        other => other,
    };
    let op = operation(request)?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let started = Instant::now();
    macro_rules! request {
        ($($fields:tt)*) => {
            event!("service.request", "request_id": id, "operation": op, "caller": caller.origin(), $($fields)*)
        };
    }
    match request {
        Request::Submit(Command::Ask {
            request, target, ..
        }) => {
            request!("request": desktop_request(&request.0), "conversation": target.conversation().0);
        }
        Request::Answer {
            task,
            answer: message,
            ..
        }
        | Request::Steer { task, message } => {
            request!("task": task, "text": message);
        }
        Request::Stop { task } | Request::Retry { task } | Request::Follow { task, .. } => {
            request!("task": task);
        }
        Request::Decide { card, answer, .. } => {
            request!("card": card, "text": answer);
        }
        Request::Approve { approval, allow } => {
            request!("approval": approval, "allow": allow);
        }
        Request::DecideDesktop { allow, .. } => {
            request!("allow": allow);
        }
        Request::Tool { name, .. } => {
            let tool = crate::tools::DECLARED
                .iter()
                .find(|tool| tool.name == name.as_str())
                .map_or("unknown", |tool| tool.name);
            request!("tool": tool);
        }
        Request::System1Hook { event } => {
            let hook = match event.event.as_str() {
                name @ ("UserPromptSubmit" | "execute.after" | "PostToolUse" | "launch"
                | "close" | "policy" | "delivered" | "result") => name,
                _ => "unknown",
            };
            request!("hook": hook);
        }
        Request::SetPower(change) => {
            let power = &change.value;
            request!("device": power.device.get(),
                "wake": power.wake, "sleep": power.sleep, "start_hour": power.start_hour, "end_hour": power.end_hour);
        }
        Request::Maintain(change) => {
            let action = match change.value.action {
                Action::Sleep => "sleep",
                Action::Wake => "wake",
                Action::LimitConcurrency(_) => "limit_concurrency",
                Action::Reclaim(_) => "reclaim",
            };
            request!("action": action, "device": change.value.device.get());
        }
        _ => request!(),
    }
    Some(Pending {
        operation: op,
        id,
        started,
    })
}

pub(crate) fn finish(op: Option<Pending>, reply: Option<&Reply>) {
    let Some(Pending {
        operation,
        id,
        started,
    }) = op
    else {
        return;
    };
    let outcome = reply.map_or("interrupted", |reply| match reply {
        Reply::Refused { .. } => "refused",
        Reply::Pending(_) => "pending",
        Reply::System1Conflict(_) => "conflict",
        Reply::System1Hook(HookResult::Unchanged) => "unchanged",
        Reply::System1Hook(HookResult::Append(_)) => "append",
        Reply::System1Hook(HookResult::Replace(_)) => "replace",
        Reply::Maintenance(decision) if !decision.applied => "deferred",
        Reply::Accepted { .. } => "accepted",
        _ => "ok",
    });
    event!("service.reply", "operation": operation, "request_id": id, "outcome": outcome,
        "duration_ms": started.elapsed().as_millis(),
        "task": if let Some(Reply::Accepted { task }) = reply { Some(task) } else { None });
}

pub(super) fn cloud(
    before: Option<&orbist_protocol::cloud::CloudView>,
    after: &orbist_protocol::cloud::CloudView,
) {
    if before.is_none_or(|view| view.sync != after.sync) {
        let sync = &after.sync;
        event!("cloud.sync", "provider": sync.destination.kind, "pending": sync.pending,
            "stalled": sync.stalled, "retry_at": sync.retry_at, "last": sync.last);
    }
    if before.and_then(|view| view.migration.as_ref()) != after.migration.as_ref() {
        event!("cloud.migration", "phase": after.migration.as_ref().map(|m| m.phase),
            "from": after.migration.as_ref().map(|m| m.from.kind),
            "to": after.migration.as_ref().map(|m| m.to.kind));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::{Caller, Command, Reply, Request, begin, finish, operation};
    use orbist_domain::projects::NavigationTarget;
    use serde_json::json;

    #[test]
    fn skips_drafts_and_read_polls() {
        for request in [
            Request::Submit(Command::SaveDraft {
                target: NavigationTarget::Global,
                text: "unsent".into(),
            }),
            Request::View,
            Request::Watch,
            Request::DeviceHealth(orbist_protocol::cloud::Id::default()),
            Request::CloudStatus(orbist_protocol::cloud::Id::default()),
        ] {
            assert_eq!(operation(&request), None);
        }
    }

    #[test]
    fn submitted_steering_keeps_task_and_text() {
        let mut events = orbist_trace::subscribe();
        let request = begin(
            &Caller::owner(),
            &Request::Steer {
                task: "trace-task".into(),
                message: "use the other route".into(),
            },
        )
        .unwrap();
        assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
            let fields = &event["fields"];
            fields["request_id"] == request.id
                && fields["operation"] == "steer"
                && fields["caller"] == "local"
                && fields["task"] == "trace-task"
                && fields["text"] == "use the other route"
        }));
    }

    #[test]
    fn keyed_tools_only_trace_declared_name_and_outcome() {
        let mut events = orbist_trace::subscribe();
        let op = begin(
            &Caller::owner(),
            &Request::Keyed {
                key: "private-id".into(),
                request: Box::new(Request::Tool {
                    agent: "private-agent".into(),
                    name: "task_create".into(),
                    arguments: json!({"text": "private-message"}),
                }),
            },
        );
        let id = op.as_ref().unwrap().id;
        finish(
            op,
            Some(&Reply::Refused {
                reason: "private-reason".into(),
            }),
        );
        let records: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .filter(|event| event["fields"]["request_id"] == id)
            .map(|event| event["fields"].clone())
            .collect();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["tool"], "task_create");
        assert_eq!(records[1]["outcome"], "refused");
        assert!(!json!(records).to_string().contains("private-"));
    }
}
