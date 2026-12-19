#![deny(
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants
)]

use super::cloud::Caller;
use orbist_protocol::{Command, LocalReply as Reply, LocalRequest as Request, cloud::Action};
use orbist_system1::HookResult;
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

macro_rules! quiet_reads {
    () => {
        Request::CloudStatus(..)
            | Request::SyncConflicts(..)
            | Request::DeviceHealth(..)
            | Request::DeviceHistory(..)
            | Request::ReadPermissions
            | Request::ReadSystem1 { .. }
            | Request::View
            | Request::Status
            | Request::Watch
            | Request::Records { .. }
            | Request::PreviewRetain { .. }
            | Request::ServiceReport
            | Request::Tools { .. }
            | Request::RecallLessons { .. }
            | Request::CommandRecord { .. }
            | Request::ListKnowledge
            | Request::AppliedSettings
            | Request::HeavyStatus
            | Request::DiscoverDevices
            | Request::MachineConfiguration { .. }
    };
}

macro_rules! operation_only {
    () => {
        Request::Fleet(..)
            | Request::DeviceConfig { .. }
            | Request::SetDeviceSetting { .. }
            | Request::DeviceSignIn { .. }
            | Request::ApplySetting { .. }
            | Request::StartHeavy { .. }
            | Request::StopHeavy
            | Request::PlanCloud(..)
            | Request::ApplyCloud(..)
            | Request::ResumeMove(..)
            | Request::RollbackMove(..)
            | Request::CleanupSource(..)
            | Request::UpgradeService(..)
            | Request::SignIn(..)
            | Request::ApproveDevice(..)
            | Request::RevokeDevice(..)
            | Request::SetSync(..)
            | Request::RetrySync(..)
            | Request::ResolveSync(..)
            | Request::ResolveConflicts(..)
            | Request::SetNetworkMode(..)
            | Request::RequestKitExport(..)
            | Request::ExportAccountKit(..)
            | Request::RetireAccountKit(..)
            | Request::UnlockWorkspace(..)
            | Request::PreviewRestore(..)
            | Request::ConfirmRestore(..)
            | Request::ScanMachine(..)
            | Request::EditInventory(..)
            | Request::ConfigureInventory(..)
            | Request::StartSetup(..)
            | Request::ResumeSetup(..)
            | Request::RollbackSetup(..)
            | Request::QueueMobile(..)
            | Request::EditSystem1 { .. }
            | Request::RequerySystem1 { .. }
            | Request::Select { .. }
            | Request::RequestDesktop { .. }
            | Request::AllowDesktop { .. }
            | Request::ForgetDesktop { .. }
            | Request::InvitePhone
            | Request::RevokeInvites
            | Request::RemovePhone { .. }
            | Request::ChooseLogin { .. }
            | Request::Shutdown
            | Request::ShutdownIfIdle { .. }
            | Request::AddProject { .. }
            | Request::RemoveProject { .. }
            | Request::EditProject { .. }
            | Request::SelectModel { .. }
            | Request::EditRule { .. }
            | Request::RemoveRule { .. }
            | Request::CopyRunbook { .. }
            | Request::EnableRunbook { .. }
            | Request::ApproveProposal { .. }
            | Request::DismissProposal { .. }
            | Request::RemoveJob { .. }
            | Request::RevokeAlways { .. }
            | Request::CheckProcess { .. }
            | Request::SetHeavyConfig { .. }
            | Request::RunHeavy { .. }
            | Request::RunServiceAction { .. }
            | Request::Revoke { .. }
            | Request::DeviceUpdate { .. }
            | Request::DeviceRestart { .. }
            | Request::RenameDevice { .. }
            | Request::ChangeDeviceAddress { .. }
            | Request::AuthorizeDevice { .. }
            | Request::CancelPairing { .. }
            | Request::RevokePairing { .. }
            | Request::EditMachineSetting { .. }
            | Request::ResolveSettingConflict { .. }
            | Request::SetStandaloneHomes { .. }
            | Request::PreviewImportHome { .. }
            | Request::ImportHome { .. }
            | Request::CorrectInventory { .. }
            | Request::SetInventoryPush { .. }
            | Request::StoreCredential { .. }
            | Request::PiKey { .. }
            | Request::CustomEndpoint { .. }
            | Request::CheckSecret { .. }
            | Request::SaveSecret { .. }
            | Request::RemoveSecret { .. }
            | Request::MachinePolicy { .. }
            | Request::SetRunLimits { .. }
            | Request::ContextUsage
            | Request::SetRoutingMode { .. }
            | Request::SetProviderMode { .. }
            | Request::DecideRoute { .. }
            | Request::ConfigureAccount { .. }
            | Request::AdmitSharedRun { .. }
            | Request::ChangeAccount { .. }
            | Request::RefreshQuota
            | Request::StartAccountSignIn { .. }
            | Request::Browser { .. }
            | Request::AccountSignInCode { .. }
            | Request::CancelAccountSignIn { .. }
            | Request::StartForgeSignIn { .. }
            | Request::CancelForgeSignIn { .. }
            | Request::Deliver { .. }
            | Request::DisconnectForge { .. }
            | Request::ConfigureIntegration { .. }
            | Request::CheckIntegration { .. }
            | Request::SetIntegrationPolicy { .. }
            | Request::InvokeIntegration { .. }
            | Request::EnableIntegration { .. }
            | Request::EnableAction { .. }
            | Request::RemoveIntegration { .. }
            | Request::StartHomeMove { .. }
            | Request::CancelHomeMove { .. }
            | Request::RetryHomeMove { .. }
            | Request::ManualTakeover { .. }
            | Request::PlannedTakeover { .. }
            | Request::AppointStandby { .. }
            | Request::AppointWitness { .. }
            | Request::SetPhoneApprover { .. }
            | Request::ConfigureMediaProvider { .. }
            | Request::WithdrawMediaProvider { .. }
            | Request::InvokeMediaProvider { .. }
            | Request::ExportData { .. }
            | Request::ConfirmRetain { .. }
            | Request::ResetData { .. }
            | Request::ExpireSession { .. }
            | Request::TeachLesson { .. }
            | Request::SaveRunbook { .. }
            | Request::AllowCommands { .. }
            | Request::WithdrawCommands { .. }
            | Request::RunCommand { .. }
            | Request::PinTask { .. }
            | Request::CloseTask { .. }
            | Request::RetainTasks { .. }
            | Request::ExportHistory
            | Request::SetCopyRetention { .. }
            | Request::CreateWorkspace { .. }
            | Request::SwitchWorkspace { .. }
            | Request::AddRepository { .. }
            | Request::RemoveRepository { .. }
            | Request::MoveRepository { .. }
            | Request::SelectRepository { .. }
            | Request::RunGit { .. }
            | Request::SaveKnowledge { .. }
            | Request::RemoveKnowledge { .. }
            | Request::EnableKnowledgeCollection { .. }
            | Request::NoteKnowledgeUsed { .. }
            | Request::ShareArtifact { .. }
            | Request::OpenArtifact { .. }
            | Request::SetSpecLocation { .. }
            | Request::PublishSpec { .. }
            | Request::SaveInstructions { .. }
            | Request::CheckDrift { .. }
            | Request::NoteCorrection { .. }
            | Request::NoteFailure { .. }
            | Request::ApproveSuggestion { .. }
            | Request::DismissSuggestion { .. }
            | Request::UndoPreference { .. }
            | Request::PromotePreference { .. }
            | Request::RecordEvidence { .. }
            | Request::PinNote { .. }
            | Request::UnpinNote { .. }
            | Request::ApproveAlways { .. }
            | Request::StartFreeze { .. }
            | Request::StopFreeze
            | Request::ExportCorpus { .. }
    };
}

fn desktop_request(value: &str) -> Option<&str> {
    orbist_trace::skip!("Only validated desktop IDs are attached to service.request");
    let (start, counter) = value.strip_prefix("desktop-")?.split_once('-')?;
    start.parse::<u128>().ok()?;
    counter.parse::<u64>().ok()?;
    Some(value)
}

fn hook_name(event: &str) -> &str {
    orbist_trace::skip!("Only known hook names may appear in service.request");
    match event {
        "UserPromptSubmit" | "execute.after" | "PostToolUse" | "launch" | "close" | "policy"
        | "delivered" | "result" => event,
        _ => "unknown",
    }
}

fn maintain_action(action: &Action) -> &'static str {
    orbist_trace::skip!("Maps maintenance action enum to a static trace label");
    match action {
        Action::Sleep => "sleep",
        Action::Wake => "wake",
        Action::LimitConcurrency(_) => "limit_concurrency",
        Action::Reclaim(_) => "reclaim",
    }
}

pub(crate) fn begin(caller: &Caller, mut request: &Request) -> Option<Pending> {
    if !orbist_trace::enabled() {
        return None;
    }
    loop {
        let operation: &'static str = request.into();
        macro_rules! request {
            ($($fields:tt)*) => {{
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let started = Instant::now();
                orbist_trace::event!("service.request", "request_id": id,
                    "operation": operation, "caller": caller.origin(), $($fields)*);
                return Some(Pending { operation, id, started });
            }};
        }
        match request {
            Request::Keyed { request: inner, .. } => request = inner,
            Request::Submit(Command::SaveDraft { .. }) => {
                orbist_trace::skip!("Unsent drafts stay private");
                return None;
            }
            quiet_reads!() => {
                orbist_trace::skip!("Repeated read-only queries and watches");
                return None;
            }
            operation_only!() => request!(),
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
            Request::SteerRun { task, .. }
            | Request::ReconcileEffect { task, .. }
            | Request::RestoreCheckpoint { task, .. }
            | Request::RewindConversation { task, .. }
            | Request::Stop { task }
            | Request::Retry { task }
            | Request::Follow { task, .. } => {
                request!("task": task);
            }
            Request::Decide { card, answer, .. } => {
                request!("card": card, "text": answer);
            }
            Request::Approve {
                approval, allow, ..
            } => {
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
                request!("hook": hook_name(&event.event));
            }
            Request::SetPower(change) => {
                let power = &change.value;
                request!("device": power.device.get(),
                    "wake": power.wake, "sleep": power.sleep, "start_hour": power.start_hour, "end_hour": power.end_hour);
            }
            Request::Maintain(change) => {
                request!(
                    "action": maintain_action(&change.value.action),
                    "device": change.value.device.get()
                );
            }
        }
    }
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
        Reply::Cloud(_)
        | Reply::CloudPlan(_)
        | Reply::Migration(_)
        | Reply::Identity(_)
        | Reply::Sync(_)
        | Reply::SyncConflicts(_)
        | Reply::KitRequest(_)
        | Reply::AccountKit(_)
        | Reply::RecoveryPreview(_)
        | Reply::Restored(_)
        | Reply::Inventory(_)
        | Reply::Setup(_)
        | Reply::Health(_)
        | Reply::History(_)
        | Reply::System1(_)
        | Reply::System1Page(_)
        | Reply::Done
        | Reply::View(_)
        | Reply::Status(_)
        | Reply::Tools(_)
        | Reply::Output(_)
        | Reply::Records { .. }
        | Reply::FreezeStopped { .. }
        | Reply::CorpusExported { .. }
        | Reply::Maintenance(_)
        | Reply::DiscoveredDevices(_)
        | Reply::Pairing(_)
        | Reply::MachineConfiguration(_)
        | Reply::ImportPreview(_) => "ok",
    });
    orbist_trace::event!("service.reply", "operation": operation, "request_id": id, "outcome": outcome,
        "duration_ms": started.elapsed().as_millis(),
        "task": if let Some(Reply::Accepted { task }) = reply { Some(task) } else { None });
}

pub(super) fn cloud(
    before: Option<&orbist_protocol::cloud::CloudView>,
    after: &orbist_protocol::cloud::CloudView,
) {
    if before.is_none_or(|view| view.network != after.network) {
        orbist_trace::event!(
            "cloud.network",
            "mode": format!("{:?}", after.network).to_lowercase()
        );
    }
    if before.is_none_or(|view| view.sync != after.sync) {
        let sync = &after.sync;
        orbist_trace::event!("cloud.sync", "provider": sync.destination.kind, "pending": sync.pending,
            "stalled": sync.stalled, "retry_at": sync.retry_at, "last": sync.last);
    }
    if before.and_then(|view| view.migration.as_ref()) != after.migration.as_ref() {
        orbist_trace::event!("cloud.migration", "phase": after.migration.as_ref().map(|m| m.phase),
            "from": after.migration.as_ref().map(|m| m.from.kind),
            "to": after.migration.as_ref().map(|m| m.to.kind));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::{Caller, Command, Reply, Request, begin, finish};
    use orbist_domain::projects::NavigationTarget;
    use serde_json::json;

    #[test]
    fn skips_drafts_and_read_polls_even_inside_keyed_requests() {
        let _events = orbist_trace::subscribe();
        for request in [
            Request::Submit(Command::SaveDraft {
                target: NavigationTarget::Global,
                text: "unsent".into(),
            }),
            Request::View,
            Request::Watch,
            Request::ReadPermissions,
            Request::ListKnowledge,
            Request::AppliedSettings,
            Request::HeavyStatus,
            Request::DeviceHealth(orbist_protocol::cloud::Id::default()),
            Request::CloudStatus(orbist_protocol::cloud::Id::default()),
        ] {
            assert!(begin(&Caller::owner(), &request).is_none());
            let nested = request.keyed("first".into()).keyed("second".into());
            assert!(begin(&Caller::owner(), &nested).is_none());
        }
    }

    #[test]
    fn fleet_trace_omits_the_action_payload() {
        let mut events = orbist_trace::subscribe();
        let request = Request::Fleet(orbist_protocol::fleet::Action::Cancel {
            id: "private-move".into(),
        });
        let op = begin(&Caller::owner(), &request).unwrap();
        let event = std::iter::from_fn(|| events.try_recv().ok())
            .find(|event| event["fields"]["request_id"] == op.id)
            .unwrap();
        assert_eq!(event["fields"]["operation"], "fleet");
        assert!(!event.to_string().contains("private-move"));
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
    fn desktop_steering_request_omits_unconfirmed_text() {
        let mut events = orbist_trace::subscribe();
        let request = begin(
            &Caller::owner(),
            &Request::SteerRun {
                task: "trace-task".into(),
                target: "trace-task:42:0".into(),
                message: "unconfirmed message".into(),
            }
            .keyed("trace-key".into()),
        )
        .unwrap();
        let event = std::iter::from_fn(|| events.try_recv().ok())
            .find(|event| event["fields"]["request_id"] == request.id)
            .unwrap();
        assert_eq!(event["fields"]["task"], "trace-task");
        assert!(!event.to_string().contains("unconfirmed message"));
    }

    #[test]
    fn keyed_tools_only_trace_declared_name_and_outcome() {
        let mut events = orbist_trace::subscribe();
        let tool = Request::Tool {
            agent: "private-agent".into(),
            name: "task_create".into(),
            arguments: json!({"text": "private-message"}),
        }
        .keyed("private-id".into())
        .keyed("private-outer-id".into());
        let op = begin(&Caller::owner(), &tool);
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
        assert_eq!(records[0]["operation"], "tool");
        assert_eq!(records[0]["tool"], "task_create");
        assert_eq!(records[1]["outcome"], "refused");
        assert!(!json!(records).to_string().contains("private-"));
    }

    #[test]
    fn browser_sign_in_is_private() {
        let mut events = orbist_trace::subscribe();
        let request = Request::Browser {
            task: "private-task".into(),
            action: orbist_protocol::local::BrowserAction::SignIn("private-password".into()),
        };
        let op = begin(&Caller::owner(), &request).unwrap();
        finish(Some(op), Some(&Reply::Output(json!("private-page"))));
        let records: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .filter(|event| event["fields"]["request_id"] == op.id)
            .collect();
        assert_eq!(records.len(), 2);
        assert!(!json!(records).to_string().contains("private-"));
        assert!(!format!("{request:?}").contains("private-password"));
    }

    #[test]
    fn secret_requests_record_only_operation_and_outcome() {
        let mut events = orbist_trace::subscribe();
        let op = begin(
            &Caller::owner(),
            &Request::StoreCredential {
                name: "private-secret-name".into(),
                value: orbist_protocol::Credential("private-canary".into()),
            },
        )
        .unwrap();
        finish(Some(op), None);
        let records: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .filter(|event| event["fields"]["request_id"] == op.id)
            .collect();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["fields"]["operation"], "store_credential");
        assert_eq!(records[1]["fields"]["outcome"], "interrupted");
        assert!(!json!(records).to_string().contains("private-"));
    }

    #[test]
    fn media_provider_requests_omit_credentials_and_prompts() {
        let mut events = orbist_trace::subscribe();
        let configure = begin(
            &Caller::owner(),
            &Request::ConfigureMediaProvider {
                kind: orbist_protocol::MediaKind::Search,
                name: "brave".into(),
                model: String::new(),
                endpoint: "https://private-search.example/v1".into(),
                api_key: Some("sk-private-media-key".into()),
            },
        )
        .unwrap();
        finish(Some(configure), Some(&Reply::Done));
        let invoke = begin(
            &Caller::owner(),
            &Request::InvokeMediaProvider {
                kind: orbist_protocol::MediaKind::Search,
                effect: "q1".into(),
                prompt: "private-search-query".into(),
            },
        )
        .unwrap();
        finish(
            Some(invoke),
            Some(&Reply::Output(json!({ "output": "ok" }))),
        );
        let records: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .filter(|event| {
                event["fields"]["request_id"] == configure.id
                    || event["fields"]["request_id"] == invoke.id
            })
            .collect();
        assert_eq!(records.len(), 4);
        let serialized = json!(records).to_string();
        assert!(!serialized.contains("sk-private-media-key"));
        assert!(!serialized.contains("private-search"));
    }
}
