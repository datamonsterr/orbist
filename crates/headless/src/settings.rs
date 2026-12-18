use std::path::{Path, PathBuf};

use orbist_domain::{
    projects::{NavigationTarget, ProjectId, RepositoryId},
    tasks::TaskId,
};
use orbist_engine::{
    desktop::{self, Journal},
    execution, work,
};
use orbist_fleet::Coordinator;
use orbist_protocol::{
    AccountAction, DEVICE_CONTROL, DeviceControl, KnowledgeKind, LocalReply, LocalRequest, NodeKey,
    ProjectEdit, RuleEdit,
};
use orbist_store::{Confirmation, Scope};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::view::PRINCIPAL;

type Outcome = Result<(), String>;

#[allow(clippy::needless_pass_by_value)]
fn text(error: impl ToString) -> String {
    error.to_string()
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(text)
}

fn decode_scopes(scopes: Vec<String>) -> Result<Vec<Scope>, String> {
    orbist_trace::skip!("Pure scope validation before store export or reset");
    if scopes.is_empty() {
        return Err("choose at least one scope".to_owned());
    }
    scopes
        .into_iter()
        .map(|scope| decode::<Scope>(Value::String(scope)))
        .collect()
}

fn export_data(home: &Coordinator, scopes: Vec<String>) -> Result<LocalReply, String> {
    let scopes = decode_scopes(scopes)?;
    let export = home.export(&scopes).map_err(text)?;
    orbist_trace::event!(
        "settings.export_data",
        "scopes": scopes.len(),
        "records": export.records.len()
    );
    Ok(LocalReply::Output(
        serde_json::to_value(export).map_err(text)?,
    ))
}

fn preview_retain(home: &Coordinator, scope: &str, older_than: u64) -> Result<LocalReply, String> {
    orbist_trace::skip!("Read-only retention preview before destructive confirmation");
    let decoded: Scope = decode(Value::String(scope.to_owned()))?;
    let keys: Vec<String> = home
        .records(decoded)
        .map_err(text)?
        .into_iter()
        .filter(|record| record.updated_at < older_than)
        .map(|record| record.key)
        .collect();
    Ok(LocalReply::Output(json!({
        "scope": scope,
        "older_than": older_than,
        "count": keys.len(),
        "keys": keys,
    })))
}

fn confirm_retain(
    home: &mut Coordinator,
    scope: String,
    older_than: u64,
    confirm_scope: String,
    confirm_older_than: u64,
) -> Result<LocalReply, String> {
    let scope: Scope = decode(Value::String(scope))?;
    let confirm_scope: Scope = decode(Value::String(confirm_scope))?;
    let removed = home
        .retain(
            scope,
            older_than,
            Confirmation::Retain(confirm_scope, confirm_older_than),
        )
        .map_err(text)?;
    orbist_trace::event!("settings.confirm_retain", "removed": removed);
    Ok(LocalReply::Output(json!({ "removed": removed })))
}

fn reset_data(home: &mut Coordinator, scopes: Vec<String>, confirm_scopes: Vec<String>) -> Outcome {
    let scopes = decode_scopes(scopes)?;
    let confirmed: Vec<Scope> = confirm_scopes
        .into_iter()
        .map(|scope| decode::<Scope>(Value::String(scope)))
        .collect::<Result<_, _>>()?;
    home.reset(&scopes, Confirmation::Reset(&confirmed))
        .map_err(text)?;
    orbist_trace::event!("settings.reset_data", "scopes": scopes.len());
    Ok(())
}

fn records(home: &Coordinator, scope: String) -> Result<LocalReply, String> {
    let records = home
        .records(decode(Value::String(scope))?)
        .map_err(text)?
        .iter()
        .filter(|record| {
            ![crate::service::cloud::PREFIX, "health/", "setup/session/"]
                .iter()
                .any(|prefix| record.key.starts_with(prefix))
        })
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()
        .map_err(text)?;
    Ok(LocalReply::Records { records })
}

fn add_project(home: &mut Coordinator, folder: &str, goal: &str) -> Outcome {
    let path = Path::new(folder).canonicalize().map_err(text)?;
    if !path.is_dir() {
        return Err(format!("{} is not a folder", path.display()));
    }
    let repositories: Vec<PathBuf> = path
        .join(".git")
        .exists()
        .then(|| path.clone())
        .into_iter()
        .collect();
    let id = work::register(home, &path, &repositories).map_err(text)?;
    work::finish_setup(home, id).map_err(text)?;
    work::create_project(home, id, goal).map_err(|refusal| format!("{refusal:?}"))
}

fn edit_project(home: &mut Coordinator, id: u64, edit: ProjectEdit) -> Outcome {
    orbist_trace::event!("settings.project_edited", "project": id);
    let mut saved = desktop::all_projects(home)
        .map_err(text)?
        .into_iter()
        .find(|project| project.id == ProjectId(id))
        .ok_or("no such project")?;
    let settings = &mut saved.settings;
    match edit {
        ProjectEdit::Name(name) => settings.name = name,
        ProjectEdit::Tag(tag) => {
            if !settings.tags.contains(&tag) {
                settings.tags.push(tag);
            }
        }
        ProjectEdit::Cap(amount) => {
            settings.cap = Some(amount);
            settings.cost_limit = 1;
        }
        ProjectEdit::Grant(action, on) => {
            if !matches!(
                action.as_str(),
                "pr" | "check" | "review" | "merge" | "deploy" | "batch-paused"
            ) {
                return Err("Unknown delivery grant".into());
            }
            settings.grants.retain(|key| key != &action);
            if on {
                settings.grants.push(action);
            }
        }
        ProjectEdit::Rigor(3..)
        | ProjectEdit::Autonomy(3..)
        | ProjectEdit::Delivery(3..)
        | ProjectEdit::CostLimit(3..) => return Err("Invalid project option".into()),
        ProjectEdit::Rigor(rigor) => settings.rigor = rigor,
        ProjectEdit::CostLimit(limit) => settings.cost_limit = limit,
        ProjectEdit::Delivery(delivery) => settings.delivery = delivery,
        ProjectEdit::Autonomy(autonomy) => settings.autonomy = autonomy,
        ProjectEdit::Priority(priority) => settings.priority = priority,
        ProjectEdit::SpecPath(path) => {
            work::set_spec_location(home, saved.id, &path).map_err(text)?;
            settings.spec_path = path;
        }
    }
    desktop::save_project(home, saved.id, settings).map_err(text)
}

fn edit_rule(home: &mut Coordinator, id: u64, edit: RuleEdit) -> Outcome {
    let mut rule = desktop::rules(home)
        .map_err(text)?
        .into_iter()
        .find(|rule| rule.id == id)
        .ok_or("no such rule")?;
    match edit {
        RuleEdit::Approve(declared) => rule.approved = Some(declared),
        RuleEdit::What(what) => rule.what = what,
        RuleEdit::Draft {
            when,
            what,
            only_if,
            minutes,
        } => {
            rule.when = when;
            rule.what = what;
            rule.only_if = only_if;
            rule.minutes = minutes;
        }
        RuleEdit::Frequency(frequency) => {
            rule.when = match rule.when.split_once(" at ") {
                Some((_, time)) => format!("{frequency} at {time}"),
                None => frequency,
            };
        }
        RuleEdit::Zone(zone) => rule.zone = zone,
        RuleEdit::Project(project) => rule.project = project,
    }
    desktop::save_rule(home, &rule).map(drop).map_err(text)
}

fn follow(home: &mut Coordinator, target: NavigationTarget, task: &str, notice: &str) -> Outcome {
    let link = work::Link {
        target,
        task,
        notice,
    };
    work::follow(home, PRINCIPAL, &link).map_err(|refusal| format!("{refusal:?}"))
}

fn data_reply(result: Result<LocalReply, String>) -> LocalReply {
    orbist_trace::skip!("Pure reply wrapper; called handlers record store transitions");
    result.unwrap_or_else(|reason| LocalReply::Refused { reason })
}

fn settings_reply(result: Result<(), orbist_fleet::ReplicaError>) -> LocalReply {
    orbist_trace::skip!("Formats the result of a recorded router change");
    result.map_or_else(
        |error| LocalReply::Refused {
            reason: text(error),
        },
        |()| LocalReply::Done,
    )
}

fn data_request(home: &mut Coordinator, request: &LocalRequest) -> Option<LocalReply> {
    orbist_trace::skip!("Dispatches local data requests to traced handlers");
    match request {
        LocalRequest::SetRoutingMode { mode } => {
            if !matches!(mode.as_str(), "Active" | "Preview" | "Upstream") {
                return Some(LocalReply::Refused {
                    reason: "Unknown routing mode".into(),
                });
            }
            Some(settings_reply(execution::set_routing_mode(
                &mut Journal(home),
                mode,
            )))
        }
        LocalRequest::SetProviderMode {
            provider,
            one_active,
        } => {
            if !execution::Harness::ALL
                .iter()
                .any(|h| format!("{h:?}").eq_ignore_ascii_case(provider))
            {
                return Some(LocalReply::Refused {
                    reason: "Unknown provider".into(),
                });
            }
            Some(settings_reply(execution::set_provider_mode(
                &mut Journal(home),
                &provider.to_ascii_lowercase(),
                if *one_active { "one_active" } else { "spread" },
            )))
        }
        LocalRequest::DecideRoute { task } => Some(data_reply(
            desktop::route_details(home, task)
                .map_err(text)
                .and_then(|rows| {
                    serde_json::to_value(rows)
                        .map(LocalReply::Output)
                        .map_err(text)
                }),
        )),
        LocalRequest::Records { scope } => Some(data_reply(records(home, scope.clone()))),
        LocalRequest::ExportData { scopes } => Some(data_reply(export_data(home, scopes.clone()))),
        LocalRequest::PreviewRetain { scope, older_than } => {
            Some(data_reply(preview_retain(home, scope, *older_than)))
        }
        LocalRequest::ConfirmRetain {
            scope,
            older_than,
            confirm_scope,
            confirm_older_than,
        } => Some(data_reply(confirm_retain(
            home,
            scope.clone(),
            *older_than,
            confirm_scope.clone(),
            *confirm_older_than,
        ))),
        LocalRequest::ResetData {
            scopes,
            confirm_scopes,
        } => Some(
            reset_data(home, scopes.clone(), confirm_scopes.clone()).map_or_else(
                |reason| LocalReply::Refused { reason },
                |()| LocalReply::Done,
            ),
        ),
        LocalRequest::CreateWorkspace { name } => Some(data_reply(
            work::create_workspace(home, name)
                .map_err(text)
                .and_then(|record| {
                    Ok(LocalReply::Output(
                        serde_json::to_value(record).map_err(text)?,
                    ))
                }),
        )),
        LocalRequest::RunGit { target, arguments } => Some(data_reply({
            let args: Vec<&str> = arguments.iter().map(String::as_str).collect();
            work::run_git(home, *target, &args)
                .map_err(text)
                .map(|output| LocalReply::Output(json!({ "output": output })))
        })),
        LocalRequest::ListKnowledge => Some(data_reply(list_knowledge(home))),
        LocalRequest::OpenArtifact { task, name } => {
            Some(data_reply(open_artifact(home, task, name)))
        }
        _ => None,
    }
}

fn device_control(home: &mut Coordinator, target: &str, action: DeviceControl) -> Outcome {
    let Some(node) = desktop::fleet::resolve_member(home, target) else {
        orbist_trace::event!("device.control_refused", "reason": "not_found");
        return Err(format!("No such device: {target}"));
    };
    let capabilities = home.capabilities(&node);
    if !capabilities.contains(DEVICE_CONTROL)
        || (action == DeviceControl::Restart
            && !capabilities.contains(orbist_protocol::DEVICE_RESTART))
    {
        orbist_trace::event!("device.control_refused", "reason": "unsupported");
        return Err("This peer does not support remote update or restart.".to_owned());
    }
    home.order_control(&node, action).map(drop).map_err(text)?;
    orbist_trace::event!("device.control_ordered");
    Ok(())
}

fn rename_device(home: &mut Coordinator, target: &str, name: &str) -> Outcome {
    let Some(node) = desktop::fleet::resolve_member(home, target) else {
        orbist_trace::event!("device.rename_refused", "reason": "not_found");
        return Err(format!("No such device: {target}"));
    };
    home.rename_member(&node, name)
        .map_err(|refusal| format!("{refusal:?}"))?;
    orbist_trace::event!("device.renamed");
    Ok(())
}

fn change_device_address(home: &mut Coordinator, target: &str, address: &str) -> Outcome {
    let Some(node) = desktop::fleet::resolve_member(home, target) else {
        orbist_trace::event!("device.address_refused", "reason": "not_found");
        return Err(format!("No such device: {target}"));
    };
    home.set_member_address(&node, address)
        .map_err(|refusal| format!("{refusal:?}"))?;
    orbist_trace::event!("device.address_changed");
    Ok(())
}

fn output(outcome: Result<Value, String>) -> LocalReply {
    orbist_trace::skip!("Reply formatting helper; callers already trace the request");
    outcome.map_or_else(|reason| LocalReply::Refused { reason }, LocalReply::Output)
}

fn work_request(home: &mut Coordinator, data: &Path, request: LocalRequest) -> LocalReply {
    orbist_trace::skip!("Carries work request payloads that stay out of the trace");
    let done = match request {
        LocalRequest::ExpireSession { task } => {
            work::expire_session(&mut Journal(home), &TaskId(task)).map_err(text)
        }
        LocalRequest::TeachLesson { project, lesson } => {
            work::teach(home, ProjectId(project), &lesson).map_err(text)
        }
        LocalRequest::RecallLessons { project } => {
            let id = ProjectId(project);
            return output(
                work::applicable(home, id)
                    .and_then(|applicable| {
                        let episodes = work::recall(home, id)?;
                        Ok(json!({ "applicable": applicable, "episodes": episodes }))
                    })
                    .map_err(text),
            );
        }
        LocalRequest::SaveRunbook {
            project,
            name,
            steps,
        } => work::save_runbook(home, ProjectId(project), &name, &steps).map_err(text),
        LocalRequest::AllowCommands { task, limit } => {
            desktop::allow_task_commands(home, data, &task, limit)
        }
        LocalRequest::WithdrawCommands { task } => {
            work::withdraw_commands(home, &TaskId(task)).map_err(text)
        }
        LocalRequest::RunCommand { task, command } => {
            return output(
                desktop::run_task_command(home, data, &task, &command)
                    .map(|ran| json!({ "succeeded": ran.succeeded, "output": ran.output })),
            );
        }
        LocalRequest::CommandRecord { task } => {
            return output(
                work::command_record(home, &TaskId(task))
                    .map_err(text)
                    .and_then(|record| serde_json::to_value(record).map_err(text)),
            );
        }
        LocalRequest::PinTask { task } => {
            work::pin_task(home, &TaskId(task)).map_err(|refusal| format!("{refusal:?}"))
        }
        LocalRequest::CloseTask { task, at } => {
            work::close_task(home, &TaskId(task), at).map_err(|refusal| format!("{refusal:?}"))
        }
        LocalRequest::RetainTasks { cutoff, confirmed } => {
            return output(if confirmed {
                work::retain_tasks(home, cutoff)
                    .map(|removed| {
                        let tasks: Vec<String> = removed.into_iter().map(|id| id.0).collect();
                        json!({ "removed": tasks })
                    })
                    .map_err(text)
            } else {
                Err("confirm retention before removing expired tasks".to_owned())
            });
        }
        LocalRequest::ExportHistory => {
            return output(
                desktop::export_history(home)
                    .and_then(|exported| serde_json::to_value(exported).map_err(text)),
            );
        }
        other => Err(format!("{other:?} is not a settings request")),
    };
    done.map_or_else(
        |reason| LocalReply::Refused { reason },
        |()| LocalReply::Done,
    )
}

fn list_knowledge(home: &Coordinator) -> Result<LocalReply, String> {
    orbist_trace::skip!("Read-only knowledge list query");
    let entries = work::recall_entries(home).map_err(text)?;
    let collections = work::collections(home).map_err(text)?;
    let items: Vec<Value> = entries
        .into_iter()
        .map(|recalled| {
            json!({
                "id": recalled.entry.id,
                "collection": recalled.entry.collection,
                "kind": match recalled.entry.kind {
                    work::Kind::Finding => "finding",
                    work::Kind::Reference => "reference",
                    work::Kind::Direction => "direction",
                },
                "text": recalled.entry.text,
                "source": recalled.entry.source,
                "missing": recalled.missing,
            })
        })
        .collect();
    let collections: Vec<Value> = collections
        .into_iter()
        .map(|(name, enabled)| json!({ "name": name, "enabled": enabled }))
        .collect();
    Ok(LocalReply::Output(
        json!({ "entries": items, "collections": collections }),
    ))
}

fn open_artifact(home: &Coordinator, task: &str, name: &str) -> Result<LocalReply, String> {
    let viewer = home.identity().clone();
    let task_id = TaskId(task.to_owned());
    let (listed, bytes) = work::open_artifact(home, &viewer, &task_id, name).map_err(text)?;
    let preview = String::from_utf8(bytes.clone()).ok();
    orbist_trace::event!("settings.artifact_opened", "task": task, "size": bytes.len());
    Ok(LocalReply::Output(json!({
        "task": listed.task,
        "name": listed.shared.name,
        "digest": listed.shared.digest,
        "size": listed.shared.size,
        "details": listed.details,
        "content": preview,
    })))
}

fn parse_advice_kind(kind: &str) -> Result<work::Advice, String> {
    orbist_trace::skip!("Pure advice kind parser");
    match kind {
        "preference" | "Preference" => Ok(work::Advice::Preference),
        "guard" | "Guard" => Ok(work::Advice::Guard),
        _ => Err(format!("unknown suggestion kind: {kind}")),
    }
}

fn project_folder(home: &Coordinator, project: ProjectId) -> Result<PathBuf, String> {
    orbist_trace::skip!("Read-only project folder lookup");
    work::spec_folder(home, project).map_err(text)
}

fn task_root(home: &Coordinator, task: &str) -> Result<PathBuf, String> {
    orbist_trace::skip!("Read-only task workspace root lookup");
    let found = desktop::task_of(home, task)
        .map_err(text)?
        .ok_or_else(|| "no such task".to_owned())?;
    match found.target {
        NavigationTarget::Project(project) => project_folder(home, project),
        NavigationTarget::Global => Err("global tasks have no project folder".to_owned()),
    }
}

pub(crate) fn answer(
    home: &mut Coordinator,
    data: &std::path::Path,
    request: LocalRequest,
) -> LocalReply {
    orbist_trace::skip!("Carries the user's settings answer, which must stay out of the trace");
    if let Some(reply) = data_request(home, &request) {
        return reply;
    }
    if matches!(
        request,
        LocalRequest::ReadSystem1 { .. } | LocalRequest::EditSystem1 { .. }
    ) {
        return crate::system1::settings(home, data, &request);
    }
    if matches!(
        request,
        LocalRequest::ExpireSession { .. }
            | LocalRequest::TeachLesson { .. }
            | LocalRequest::RecallLessons { .. }
            | LocalRequest::SaveRunbook { .. }
            | LocalRequest::AllowCommands { .. }
            | LocalRequest::WithdrawCommands { .. }
            | LocalRequest::RunCommand { .. }
            | LocalRequest::CommandRecord { .. }
            | LocalRequest::PinTask { .. }
            | LocalRequest::CloseTask { .. }
            | LocalRequest::RetainTasks { .. }
            | LocalRequest::ExportHistory
    ) {
        return work_request(home, data, request);
    }
    apply_settings(home, data, request).map_or_else(
        |reason| LocalReply::Refused { reason },
        |()| LocalReply::Done,
    )
}

fn apply_settings(home: &mut Coordinator, data: &Path, request: LocalRequest) -> Outcome {
    orbist_trace::skip!("Dispatches settings mutations to traced engine handlers");
    match request {
        LocalRequest::AddProject { folder, goal } => add_project(home, &folder, &goal),
        LocalRequest::RemoveProject { project } => {
            let id = ProjectId(project);
            work::removal_scope(home, id)
                .and_then(|shown| work::remove_project(home, id, &shown))
                .map(drop)
                .map_err(text)
        }
        LocalRequest::EditProject { project, edit } => edit_project(home, project, edit),
        LocalRequest::SelectModel {
            slot,
            harness,
            model,
        } => decode(harness).and_then(|harness| {
            execution::select_model(&mut Journal(home), &slot, harness, &decode(model)?)
                .map(drop)
                .map_err(text)
        }),
        LocalRequest::EditRule { rule, edit } => edit_rule(home, rule, edit),
        LocalRequest::RemoveRule { rule } => desktop::remove_rule(home, rule).map_err(text),
        LocalRequest::EnableRunbook {
            project,
            name,
            enabled,
        } => work::enable_runbook(home, ProjectId(project), &name, enabled)
            .map(drop)
            .map_err(text),
        LocalRequest::ApproveProposal { name, wording } => {
            desktop::approve_proposal(home, &name, wording.as_deref()).map_err(text)
        }
        LocalRequest::DismissProposal { name } => {
            desktop::dismiss_proposal(home, &name).map_err(text)
        }
        LocalRequest::RemoveJob { scope, pid } => {
            desktop::remove_job(home, &scope, pid).map_err(text)
        }
        LocalRequest::Follow {
            target,
            task,
            notice,
        } => follow(home, target, &task, &notice),
        LocalRequest::Revoke { node } => {
            let key = desktop::fleet::resolve_member(home, &node).unwrap_or(NodeKey(node));
            home.revoke(&key).map_err(|refusal| format!("{refusal:?}"))
        }
        LocalRequest::DeviceUpdate { node, version } => {
            let version = version.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
            device_control(home, &node, DeviceControl::Update { version })
        }
        LocalRequest::DeviceRestart { node } => device_control(home, &node, DeviceControl::Restart),
        LocalRequest::RenameDevice { node, name } => rename_device(home, &node, &name),
        LocalRequest::ChangeDeviceAddress { node, address } => {
            change_device_address(home, &node, &address)
        }
        LocalRequest::StoreCredential { name, value } => {
            crate::credentials::store(home, data, name, value.0)
        }
        LocalRequest::CustomEndpoint { base, key } => {
            crate::credentials::endpoint(home, data, &base, key.0)
        }
        LocalRequest::CheckSecret { name } => crate::credentials::check(data, &name),
        LocalRequest::SaveSecret { name, use_note } => {
            crate::credentials::metadata(home, name, use_note, true)
        }
        LocalRequest::RemoveSecret { name } => crate::credentials::remove(home, data, &name),
        LocalRequest::ChangeAccount { identity, change } => {
            let change = match change {
                AccountAction::Activate => desktop::AccountChange::Activate,
                AccountAction::Pause => desktop::AccountChange::Pause,
                AccountAction::Disconnect => desktop::AccountChange::Disconnect,
                AccountAction::FirstMate => desktop::AccountChange::FirstMate,
            };
            desktop::change_account(home, &identity, change).map_err(text)
        }
        LocalRequest::EnableIntegration { name, enabled } => {
            work::enable_integration(home, &name, enabled).map_err(text)
        }
        LocalRequest::EnableAction {
            name,
            action,
            enabled,
        } => work::enable_action(home, &name, &action, enabled).map_err(text),
        LocalRequest::RemoveIntegration { name } => {
            desktop::remove_integration(home, &name).map_err(text)
        }
        LocalRequest::Fleet(action) => desktop::fleet::apply(home, &action, crate::view::millis()),
        other => apply_context_request(home, other),
    }
}

fn switch_workspace_request(home: &mut Coordinator, workspace: &str) -> Outcome {
    orbist_trace::skip!("Delegates to work::switch_workspace and updates selection");
    work::switch_workspace(home, workspace).map_err(text)?;
    let keep = work::selected(home, PRINCIPAL)
        .map_err(text)?
        .is_some_and(|target| match target {
            NavigationTarget::Global => true,
            NavigationTarget::Project(id) => {
                work::project_workspace(home, id).ok().as_deref() == Some(workspace)
            }
        });
    if !keep {
        work::select(home, PRINCIPAL, NavigationTarget::Global)
            .map_err(|refusal| format!("{refusal:?}"))?;
    }
    Ok(())
}

fn approve_suggestion_request(
    home: &mut Coordinator,
    project: u64,
    kind: &str,
    subject: &str,
    wording: Option<&str>,
    personal: bool,
    receipt: &str,
) -> Outcome {
    orbist_trace::skip!("Delegates to traced preference or runbook approval handlers");
    let id = ProjectId(project);
    let parsed = parse_advice_kind(kind)?;
    let chosen = wording.unwrap_or(subject);
    match parsed {
        work::Advice::Preference => {
            let reach = if personal {
                work::Reach::Personal
            } else {
                work::Reach::Project(id)
            };
            work::approve_preference(home, receipt, reach, chosen).map_err(text)?;
        }
        work::Advice::Guard => {
            work::save_runbook(home, id, &format!("guard: {subject}"), chosen).map_err(text)?;
        }
    }
    work::dismiss(home, id, parsed, subject).map_err(text)
}

fn record_evidence_request(
    home: &mut Coordinator,
    task: String,
    criterion: Option<String>,
    check: Option<String>,
    finish: bool,
) -> Outcome {
    orbist_trace::skip!("Delegates to traced task verification and completion handlers");
    let id = TaskId(task);
    if let Some(criterion) = criterion {
        work::require(home, &id, &criterion).map_err(|refusal| format!("{refusal:?}"))?;
    }
    if let Some(check) = check {
        work::record_check(home, &id, &check).map_err(|refusal| format!("{refusal:?}"))?;
    }
    if finish {
        let spec = desktop::task_of(home, &id.0)
            .map_err(text)?
            .and_then(|found| match found.target {
                NavigationTarget::Project(project) => project_folder(home, project)
                    .ok()
                    .and_then(|folder| work::project_layout(home, project, &folder).ok())
                    .map(|layout| layout.spec.to_string_lossy().into_owned()),
                NavigationTarget::Global => None,
            });
        work::finish_task(home, &id, spec.as_deref()).map_err(|refusal| format!("{refusal:?}"))?;
    }
    Ok(())
}

fn apply_context_request(home: &mut Coordinator, request: LocalRequest) -> Outcome {
    orbist_trace::skip!("Dispatches workspace, knowledge, and living-spec requests");
    match request {
        LocalRequest::SwitchWorkspace { workspace } => switch_workspace_request(home, &workspace),
        LocalRequest::AddRepository { project, folder } => {
            work::add_repository(home, ProjectId(project), Path::new(&folder)).map_err(text)
        }
        LocalRequest::RemoveRepository {
            project,
            repository,
        } => work::remove_repository(home, ProjectId(project), RepositoryId(repository))
            .map_err(text),
        LocalRequest::MoveRepository {
            project,
            repository,
            destination,
        } => work::move_repository(
            home,
            ProjectId(project),
            RepositoryId(repository),
            Path::new(&destination),
        )
        .map_err(text),
        LocalRequest::SelectRepository {
            project,
            repository,
        } => work::select_repository(home, ProjectId(project), RepositoryId(repository))
            .map_err(text),
        LocalRequest::SaveKnowledge {
            id,
            collection,
            kind,
            text: body,
            source,
        } => {
            let entry = work::Entry {
                id,
                collection,
                kind: match kind {
                    KnowledgeKind::Finding => work::Kind::Finding,
                    KnowledgeKind::Reference => work::Kind::Reference,
                    KnowledgeKind::Direction => work::Kind::Direction,
                },
                text: body,
                source: PathBuf::from(source),
            };
            work::save_entry(home, &entry).map_err(text)
        }
        LocalRequest::RemoveKnowledge { id } => work::remove_entry(home, &id).map_err(text),
        LocalRequest::EnableKnowledgeCollection {
            collection,
            enabled,
        } => work::enable_collection(home, &collection, enabled).map_err(text),
        LocalRequest::NoteKnowledgeUsed { task, entry } => {
            work::note_knowledge_used(home, &TaskId(task), &entry).map_err(text)
        }
        LocalRequest::ShareArtifact { task, name } => {
            let root = task_root(home, &task)?;
            work::share_file(home, &TaskId(task), &root, &name).map_err(text)
        }
        other => apply_spec_and_advice_request(home, other),
    }
}

fn apply_spec_and_advice_request(home: &mut Coordinator, request: LocalRequest) -> Outcome {
    orbist_trace::skip!("Dispatches living-spec, drift, advice, and evidence requests");
    match request {
        LocalRequest::SetSpecLocation { project, path } => {
            let id = ProjectId(project);
            work::set_spec_location(home, id, &path).map_err(text)?;
            if let Ok(Some(mut saved)) = desktop::all_projects(home)
                .map(|list| list.into_iter().find(|known| known.id == id))
            {
                saved.settings.spec_path = path;
                desktop::save_project(home, id, &saved.settings).map_err(text)?;
            }
            Ok(())
        }
        LocalRequest::PublishSpec {
            project,
            update,
            base,
            content,
        } => {
            let id = ProjectId(project);
            let folder = project_folder(home, id)?;
            let file = work::project_layout(home, id, &folder).map_err(text)?.spec;
            let expected = if base.is_empty() {
                work::spec_digest("")
            } else {
                base
            };
            work::publish_spec(home, &update, &file, &expected, &content)
                .map(drop)
                .map_err(text)
        }
        LocalRequest::SaveInstructions {
            project,
            shared,
            private,
        } => {
            let id = ProjectId(project);
            let folder = project_folder(home, id)?;
            work::save_instructions(home, id, &folder, &shared, &private).map_err(text)
        }
        LocalRequest::CheckDrift {
            project,
            spec,
            documentation,
            code,
            tests,
            settings,
        } => {
            let id = ProjectId(project);
            let folder = project_folder(home, id)?;
            let sources = work::Sources {
                spec: &spec,
                documentation: &documentation,
                code: &code,
                tests: &tests,
            };
            let keys: Vec<&str> = settings.iter().map(String::as_str).collect();
            let found = work::spec_drift(&folder, &sources, &keys).map_err(text)?;
            work::store_drift(home, id, &found).map_err(text)
        }
        other => apply_advice_request(home, other),
    }
}

fn apply_advice_request(home: &mut Coordinator, request: LocalRequest) -> Outcome {
    orbist_trace::skip!("Dispatches advice, preference, and evidence requests");
    match request {
        LocalRequest::NoteCorrection {
            project,
            correction,
            evidence,
        } => work::note_correction(home, ProjectId(project), &correction, &evidence).map_err(text),
        LocalRequest::NoteFailure {
            project,
            failure,
            evidence,
            reproducible,
        } => work::note_failure(home, ProjectId(project), &failure, &evidence, reproducible)
            .map_err(text),
        LocalRequest::ApproveSuggestion {
            project,
            kind,
            subject,
            wording,
            personal,
            receipt,
        } => approve_suggestion_request(
            home,
            project,
            &kind,
            &subject,
            wording.as_deref(),
            personal,
            &receipt,
        ),
        LocalRequest::DismissSuggestion {
            project,
            kind,
            subject,
        } => {
            let parsed = parse_advice_kind(&kind)?;
            work::dismiss(home, ProjectId(project), parsed, &subject).map_err(text)
        }
        LocalRequest::UndoPreference { receipt } => {
            work::undo_preference(home, &receipt).map_err(text)
        }
        LocalRequest::PromotePreference { receipt } => {
            work::promote_preference(home, &receipt).map_err(text)
        }
        LocalRequest::RecordEvidence {
            task,
            criterion,
            check,
            finish,
        } => record_evidence_request(home, task, criterion, check, finish),
        other => Err(format!("{other:?} is not a settings request")),
    }
}
