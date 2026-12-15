use orbist_protocol::{Command, LocalReply as Reply, LocalRequest as Request, cloud::Action};
use orbist_system1::HookResult;
use orbist_trace::event;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

pub(crate) struct Pending {
    operation: &'static str,
    id: u64,
    started: Instant,
}

fn operation(request: &Request) -> Option<&'static str> {
    Some(match request {
        Request::PlanCloud(..) => "plan_cloud",
        Request::ApplyCloud(..) => "apply_cloud",
        Request::ResumeMove(..) => "resume_move",
        Request::RollbackMove(..) => "rollback_move",
        Request::CleanupSource(..) => "cleanup_source",
        Request::UpgradeService(..) => "upgrade_service",
        Request::SignIn(..) => "sign_in",
        Request::ApproveDevice(..) => "approve_device",
        Request::RevokeDevice(..) => "revoke_device",
        Request::SetSync(..) => "set_sync",
        Request::RetrySync(..) => "retry_sync",
        Request::ResolveSync(..) => "resolve_sync",
        Request::ResolveConflicts(..) => "resolve_conflicts",
        Request::PreviewRestore(..) => "preview_restore",
        Request::ConfirmRestore(..) => "confirm_restore",
        Request::ScanMachine(..) => "scan_machine",
        Request::EditInventory(..) => "edit_inventory",
        Request::ConfigureInventory(..) => "configure_inventory",
        Request::StartSetup(..) => "start_setup",
        Request::ResumeSetup(..) => "resume_setup",
        Request::RollbackSetup(..) => "rollback_setup",
        Request::SetPower(..) => "set_power",
        Request::Maintain(..) => "maintain",
        Request::QueueMobile(..) => "queue_mobile",
        Request::EditSystem1 { .. } => "edit_system1",
        Request::System1Hook { .. } => "system1_hook",
        Request::RequerySystem1 { .. } => "requery_system1",

        Request::Submit(Command::Ask { .. }) => "submit",
        Request::Select { .. } => "select",
        Request::Answer { .. } => "answer",
        Request::Decide { .. } => "decide",
        Request::Approve { .. } => "approve",
        Request::Retry { .. } => "retry",
        Request::Stop { .. } => "stop",
        Request::Steer { .. } => "steer",
        Request::RequestDesktop { .. } => "request_desktop",
        Request::DecideDesktop { .. } => "decide_desktop",
        Request::AllowDesktop { .. } => "allow_desktop",
        Request::ForgetDesktop { .. } => "forget_desktop",
        Request::InvitePhone => "invite_phone",
        Request::RevokeInvites => "revoke_invites",
        Request::RemovePhone { .. } => "remove_phone",
        Request::ChooseLogin { .. } => "choose_login",
        Request::Tool { .. } => "tool",
        Request::Shutdown => "shutdown",
        Request::Keyed { .. } => "nested_keyed",
        Request::AddProject { .. } => "add_project",
        Request::RemoveProject { .. } => "remove_project",
        Request::EditProject { .. } => "edit_project",
        Request::SelectModel { .. } => "select_model",
        Request::EditRule { .. } => "edit_rule",
        Request::RemoveRule { .. } => "remove_rule",
        Request::EnableRunbook { .. } => "enable_runbook",
        Request::ApproveProposal { .. } => "approve_proposal",
        Request::DismissProposal { .. } => "dismiss_proposal",
        Request::RemoveJob { .. } => "remove_job",
        Request::Follow { .. } => "follow",
        Request::Revoke { .. } => "revoke",
        Request::SaveSecret { .. } => "save_secret",
        Request::RemoveSecret { .. } => "remove_secret",
        Request::ChangeAccount { .. } => "change_account",
        Request::EnableIntegration { .. } => "enable_integration",
        Request::EnableAction { .. } => "enable_action",
        Request::RemoveIntegration { .. } => "remove_integration",
        Request::Submit(Command::SaveDraft { .. })
        | Request::CloudStatus(..)
        | Request::SyncConflicts(..)
        | Request::DeviceHealth(..)
        | Request::DeviceHistory(..)
        | Request::ReadSystem1 { .. }
        | Request::View
        | Request::Watch
        | Request::Records { .. }
        | Request::Tools { .. } => return None,
    })
}

pub(crate) fn begin(request: &Request) -> Option<Pending> {
    if !orbist_trace::enabled() {
        return None;
    }
    let request = match request {
        Request::Keyed { request, .. } => request.as_ref(),
        other => other,
    };
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let op = operation(request)?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let started = Instant::now();
    match request {
        Request::Answer {
            task,
            answer: message,
            ..
        }
        | Request::Steer { task, message } => {
            event!("service.request", "request_id": id, "operation": op, "task": task, "text": message);
        }
        Request::Stop { task } | Request::Retry { task } | Request::Follow { task, .. } => {
            event!("service.request", "request_id": id, "operation": op, "task": task);
        }
        Request::Decide { card, answer, .. } => {
            event!("service.request", "request_id": id, "operation": op, "card": card, "text": answer);
        }
        Request::Approve { approval, allow } => {
            event!("service.request", "request_id": id, "operation": op, "approval": approval, "allow": allow);
        }
        Request::DecideDesktop { allow, .. } => {
            event!("service.request", "request_id": id, "operation": op, "allow": allow);
        }
        Request::Tool { name, .. } => {
            let tool = crate::tools::DECLARED
                .iter()
                .find(|tool| tool.name == name.as_str())
                .map_or("unknown", |tool| tool.name);
            event!("service.request", "request_id": id, "operation": op, "tool": tool);
        }
        Request::System1Hook { event } => {
            let hook = match event.event.as_str() {
                name @ ("UserPromptSubmit" | "execute.after" | "PostToolUse" | "launch"
                | "close" | "policy" | "delivered" | "result") => name,
                _ => "unknown",
            };
            event!("service.request", "request_id": id, "operation": op, "hook": hook);
        }
        Request::SetPower(change) => {
            let power = &change.value;
            event!("service.request", "request_id": id, "operation": op, "device": power.device.get(),
                "wake": power.wake, "sleep": power.sleep, "start_hour": power.start_hour, "end_hour": power.end_hour);
        }
        Request::Maintain(change) => {
            let action = match change.value.action {
                Action::Sleep => "sleep",
                Action::Wake => "wake",
                Action::LimitConcurrency(_) => "limit_concurrency",
                Action::Reclaim(_) => "reclaim",
            };
            event!("service.request", "request_id": id, "operation": op, "action": action, "device": change.value.device.get());
        }
        _ => event!("service.request", "request_id": id, "operation": op),
    }
    Some(Pending {
        operation: op,
        id,
        started,
    })
}

pub(crate) fn finish(op: Option<Pending>, reply: &Reply) {
    let Some(Pending {
        operation,
        id,
        started,
    }) = op
    else {
        return;
    };
    let outcome = match reply {
        Reply::Refused { .. } => "refused",
        Reply::Pending(_) => "pending",
        Reply::System1Conflict(_) => "conflict",
        Reply::System1Hook(HookResult::Unchanged) => "unchanged",
        Reply::System1Hook(HookResult::Append(_)) => "append",
        Reply::System1Hook(HookResult::Replace(_)) => "replace",
        Reply::Maintenance(decision) if !decision.applied => "deferred",
        Reply::Accepted { .. } => "accepted",
        _ => "ok",
    };
    event!("service.reply", "operation": operation, "request_id": id, "outcome": outcome,
        "duration_ms": started.elapsed().as_millis(),
        "task": if let Reply::Accepted { task } = reply { Some(task) } else { None });
}

#[cfg(test)]
mod tests {
    use super::{Command, Reply, Request, begin, finish, operation};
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
        let request = begin(&Request::Steer {
            task: "trace-task".into(),
            message: "use the other route".into(),
        })
        .unwrap();
        assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
            let fields = &event["fields"];
            fields["request_id"] == request.id
                && fields["operation"] == "steer"
                && fields["task"] == "trace-task"
                && fields["text"] == "use the other route"
        }));
    }

    #[test]
    fn keyed_tools_only_trace_declared_name_and_outcome() {
        let mut events = orbist_trace::subscribe();
        let op = begin(&Request::Keyed {
            key: "private-id".into(),
            request: Box::new(Request::Tool {
                agent: "private-agent".into(),
                name: "task_create".into(),
                arguments: json!({"text": "private-message"}),
            }),
        });
        let id = op.as_ref().unwrap().id;
        finish(
            op,
            &Reply::Refused {
                reason: "private-reason".into(),
            },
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
