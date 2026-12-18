use std::path::{Path, PathBuf};

use orbist_domain::{
    projects::{NavigationTarget, ProjectId},
    tasks::TaskId,
};
use orbist_engine::{
    desktop::{self, Journal},
    execution, work,
};
use orbist_fleet::Coordinator;
use orbist_protocol::{
    AccountAction, DEVICE_CONTROL, DeviceControl, LocalReply, LocalRequest, NodeKey, ProjectEdit,
    RuleEdit,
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
    orbist_trace::event!("settings.project_edited","project":id);
    let mut saved = desktop::projects(home)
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

pub(crate) fn answer(
    home: &mut Coordinator,
    data: &std::path::Path,
    request: LocalRequest,
) -> LocalReply {
    orbist_trace::skip!("Carries the user's settings answer, which must stay out of the trace");
    if let Some(reply) = data_request(home, &request) {
        return reply;
    }
    let done = match request {
        LocalRequest::ReadSystem1 { .. } | LocalRequest::EditSystem1 { .. } => {
            return crate::system1::settings(home, data, &request);
        }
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
        other => return account_request(home, data, other),
    };
    done.map_or_else(
        |reason| LocalReply::Refused { reason },
        |()| LocalReply::Done,
    )
}

fn account_request(home: &mut Coordinator, data: &Path, request: LocalRequest) -> LocalReply {
    orbist_trace::skip!("Credential and account request payloads stay out of the trace");
    let done = match request {
        LocalRequest::StoreCredential { name, value } => {
            crate::credentials::store(home, data, name, value.0)
        }
        LocalRequest::PiKey { provider, key } => {
            crate::credentials::pi_key(home, data, &provider, key.0)
        }
        LocalRequest::CustomEndpoint { base, key } => {
            crate::credentials::endpoint(home, data, &base, key.0)
        }
        LocalRequest::CheckSecret { name } => crate::credentials::check(data, &name),
        LocalRequest::SaveSecret { name, use_note } => {
            crate::credentials::metadata(home, name, use_note, true)
        }
        LocalRequest::RemoveSecret { name } => crate::credentials::remove(home, data, &name),
        LocalRequest::ConfigureAccount {
            identity,
            setting,
            value,
        } => configure_account(home, &identity, setting, value.trim()),
        LocalRequest::AdmitSharedRun {
            identity,
            workspace,
            run,
        } => admit(home, &identity, &workspace, &run),
        LocalRequest::ChangeAccount { identity, change } => {
            let change = match change {
                AccountAction::Activate => desktop::AccountChange::Activate,
                AccountAction::Pause => desktop::AccountChange::Pause,
                AccountAction::Disconnect => desktop::AccountChange::Disconnect,
                AccountAction::FirstMate => desktop::AccountChange::FirstMate,
            };
            desktop::change_account(home, &identity, change).map_err(text)
        }
        other => return work_request(home, data, other),
    };
    done.map_or_else(
        |reason| LocalReply::Refused { reason },
        |()| LocalReply::Done,
    )
}

fn bind_account(
    journal: &mut Journal<'_>,
    account: &execution::SignIn,
    project: &str,
    role: &str,
) -> Outcome {
    orbist_trace::skip!("The settings handler records the role selection without account details");
    let model = execution::pool_account(journal, &account.identity)
        .map_err(text)?
        .metrics
        .remove("model")
        .unwrap_or_default();
    execution::bind_role(
        journal,
        &format!("{project}/{role}"),
        &execution::RoleBinding {
            driver: format!("{:?}", account.harness).to_ascii_lowercase(),
            account: account.identity.clone(),
            model,
        },
    )
    .map_err(text)
}

fn validate_workspaces(list: &[&str]) -> Outcome {
    orbist_trace::skip!("Validate private workspace identifiers before sharing");
    if list.len() < 2
        || list.iter().any(|s| {
            s.is_empty()
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        || list.iter().all(|s| *s == list[0])
    {
        return Err("Enter at least two different workspace IDs".into());
    }
    Ok(())
}

fn validate_model(journal: &Journal<'_>, account: &execution::SignIn, value: &str) -> Outcome {
    orbist_trace::skip!("Check the configured model against the reviewed endpoint listing");
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_/.:".contains(&b))
        || value.starts_with('-')
    {
        return Err("Enter a model ID".into());
    }
    if account.method == execution::Method::CustomEndpoint
        && execution::account_models(journal, &account.identity)
            .map_err(text)?
            .is_some_and(|models| !models.iter().any(|m| m == value))
    {
        return Err("Choose a model listed by this endpoint".into());
    }
    Ok(())
}

fn configure_account(
    home: &mut Coordinator,
    id: &str,
    setting: orbist_protocol::local::AccountSetting,
    value: &str,
) -> Outcome {
    use orbist_protocol::local::AccountSetting as Field;
    orbist_trace::event!("account.configure","setting":setting);
    let accounts = desktop::accounts(home).map_err(text)?;
    let account = accounts
        .iter()
        .find(|a| a.sign_in.identity == id)
        .ok_or("Account disconnected")?;
    if value.is_empty() || value.len() > 160 || value.chars().any(char::is_control) {
        return Err("Enter a single value up to 160 characters".into());
    }
    let mut journal = Journal(home);
    let positive = || {
        value
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("Enter a positive whole number")
    };
    let list: Vec<_> = value.split(',').map(str::trim).collect();
    let project = |s: &str| {
        s == "global"
            || s.parse::<u64>()
                .is_ok_and(|id| id > 0 && id.to_string() == s)
    };
    let (key, stored) = match setting {
        Field::Rename => {
            if accounts
                .iter()
                .any(|a| a.sign_in.identity != id && a.label == value)
                || execution::mask_account_label(execution::Method::Subscription, value) != value
            {
                return Err("Choose a unique public account label".into());
            }
            ("label", value.to_owned())
        }
        Field::Model => {
            validate_model(&journal, &account.sign_in, value)?;
            ("model", value.into())
        }
        Field::Price => {
            execution::set_price(&mut journal, id, positive()?).map_err(text)?;
            ("price", value.into())
        }
        Field::Budget => ("budget", positive()?.to_string()),
        Field::UseOn => {
            if !list.iter().all(|s| project(s)) {
                return Err("Enter comma-separated project IDs or global".into());
            }
            execution::set_use_on(&mut journal, id, &list).map_err(text)?;
            ("projects", list.join(","))
        }
        Field::FirstMate | Field::Crewmate => {
            if !project(value) {
                return Err("Enter a project ID or global".into());
            }
            let role = if setting == Field::FirstMate {
                "first-mate"
            } else {
                "crewmate"
            };
            bind_account(&mut journal, &account.sign_in, value, role)?;
            (role, value.into())
        }
        Field::Share => {
            validate_workspaces(&list)?;
            ("workspaces", list.join(","))
        }
        Field::Reserve | Field::Cooldown => {
            if !matches!(value, "on" | "off") {
                return Err("Enter on or off".into());
            }
            if setting == Field::Reserve {
                (
                    "reserve",
                    if value == "on" { "interactive" } else { "off" }.into(),
                )
            } else {
                ("cooldown", value.into())
            }
        }
        Field::Cap => (
            "cap",
            u32::try_from(positive()?)
                .map_err(|_| "Cap too large")?
                .to_string(),
        ),
    };
    execution::set_account_metric(&mut journal, id, key, &stored).map_err(text)
}

fn admit(home: &mut Coordinator, id: &str, workspace: &str, run: &str) -> Outcome {
    orbist_trace::event!("account.shared_admission");
    if run.len() > 160
        || run.chars().any(char::is_control)
        || !desktop::accounts(home)
            .map_err(text)?
            .iter()
            .any(|a| a.sign_in.identity == id && !a.paused)
    {
        return Err("No active account for this run".into());
    }
    let mut journal = Journal(home);
    if !execution::pool_account(&journal, id)
        .map_err(text)?
        .metrics
        .get("workspaces")
        .is_some_and(|s| s.split(',').any(|w| w == workspace))
    {
        return Err("Account not shared with this workspace".into());
    }
    if !execution::admit_shared_run(&mut journal, id, workspace, run, crate::view::millis())
        .map_err(text)?
    {
        return Err("Shared run already admitted or allowance unavailable".into());
    }
    Ok(())
}
