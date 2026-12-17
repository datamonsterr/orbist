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

pub(crate) fn probe_discovery(home: &mut Coordinator) {
    orbist_trace::skip!("Best-effort Tailscale and LAN peer discovery without auto-trust");
    let local_node = home.identity().node_key.clone();
    let now = home.now();
    if orbist_net::system_socket().is_some()
        && let Some(peers) = std::thread::spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()
                .and_then(|rt| {
                    rt.block_on(async {
                        tokio::time::timeout(
                            std::time::Duration::from_millis(350),
                            orbist_net::LocalApi::system().peers(),
                        )
                        .await
                        .ok()
                        .and_then(Result::ok)
                    })
                })
        })
        .join()
        .ok()
        .flatten()
    {
        for peer in peers {
            if peer.identity.node_key == local_node {
                continue;
            }
            if home
                .status(&peer.identity.node_key, now)
                .is_some_and(|status| status.liveness != orbist_fleet::Liveness::Revoked)
            {
                continue;
            }
            home.report_discovered(orbist_protocol::fleet::DiscoveredDevice {
                id: peer.identity.node_key.0.clone(),
                name: peer.identity.device_name,
                address: peer.address.to_string(),
                transport: "Tailscale".to_owned(),
                fingerprint: peer.identity.node_key.0,
            });
        }
    }
    if let Ok(daemon) = mdns_sd::ServiceDaemon::new()
        && let Ok(receiver) = daemon.browse("_orbist._tcp.local.")
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(120);
        while let Some(wait) = deadline.checked_duration_since(std::time::Instant::now()) {
            let Ok(event) = receiver.recv_timeout(wait) else {
                break;
            };
            if let mdns_sd::ServiceEvent::ServiceResolved(info) = event {
                let fullname = info.get_fullname().to_owned();
                let address = info
                    .get_addresses_v4()
                    .into_iter()
                    .next()
                    .map_or_else(String::new, |ip| {
                        std::net::SocketAddr::from((ip, info.get_port())).to_string()
                    });
                if address.is_empty() {
                    continue;
                }
                let name = info.get_hostname().trim_end_matches('.').to_owned();
                let node = NodeKey(fullname.clone());
                if node == local_node {
                    continue;
                }
                if home
                    .status(&node, now)
                    .is_some_and(|status| status.liveness != orbist_fleet::Liveness::Revoked)
                {
                    continue;
                }
                home.report_discovered(orbist_protocol::fleet::DiscoveredDevice {
                    id: fullname.clone(),
                    name,
                    address,
                    transport: "LAN".to_owned(),
                    fingerprint: fullname,
                });
            }
        }
        drop(daemon.stop_browse("_orbist._tcp.local."));
        drop(daemon.shutdown());
    }
}

#[allow(clippy::too_many_lines)]
fn fleet_reply(home: &mut Coordinator, data: &Path, request: &LocalRequest) -> Option<LocalReply> {
    orbist_trace::skip!("Dispatches fleet discovery, pairing, configuration and import requests");
    let now_ms = crate::view::millis();
    match request {
        LocalRequest::DiscoverDevices => {
            probe_discovery(home);
            orbist_trace::event!("device.discovered_listed");
            Some(LocalReply::DiscoveredDevices(home.discovered().to_vec()))
        }
        LocalRequest::AuthorizeDevice {
            name,
            profile,
            address: _,
            fingerprint,
        } => Some(data_reply(
            desktop::fleet::pairing::authorize(
                home,
                data,
                name,
                *profile,
                fingerprint.as_deref(),
                now_ms,
            )
            .map(|view| {
                if let Some(fp) = fingerprint.as_deref()
                    && !fp.trim().is_empty()
                {
                    drop(desktop::fleet::config::set_member_profile(
                        home,
                        &NodeKey(fp.trim().to_owned()),
                        *profile,
                    ));
                }
                LocalReply::Pairing(Box::new(view))
            }),
        )),
        LocalRequest::CancelPairing { offer_id } => Some(data_reply(
            desktop::fleet::pairing::cancel(home, offer_id).map(|()| LocalReply::Done),
        )),
        LocalRequest::RevokePairing { target } => Some(data_reply(
            desktop::fleet::pairing::revoke(home, target).map(|()| LocalReply::Done),
        )),
        LocalRequest::MachineConfiguration { node } => Some(data_reply(
            desktop::fleet::config::machine_configuration(home, node)
                .map_err(text)
                .map(|cfg| LocalReply::MachineConfiguration(Box::new(cfg))),
        )),
        LocalRequest::EditMachineSetting { node, key, value } => Some(data_reply(
            desktop::fleet::config::edit_machine_setting(home, node, key, value, now_ms)
                .map(|cfg| LocalReply::MachineConfiguration(Box::new(cfg))),
        )),
        LocalRequest::ResolveSettingConflict {
            node,
            key,
            keep_ours,
        } => Some(data_reply(
            desktop::fleet::config::resolve_setting_conflict(home, node, key, *keep_ours, now_ms)
                .map(|cfg| LocalReply::MachineConfiguration(Box::new(cfg))),
        )),
        LocalRequest::SetStandaloneHomes { node, enabled } => Some(data_reply(
            desktop::fleet::config::set_standalone_homes(home, node, *enabled)
                .map(|cfg| LocalReply::MachineConfiguration(Box::new(cfg))),
        )),
        LocalRequest::PreviewImportHome { source, local } => {
            orbist_trace::event!("home.import_preview", "local": *local);
            let unused = data.join(format!("import-preview-{now_ms}"));
            let preview = orbist_engine::setup::import::migrate(
                Path::new(source),
                &unused,
                *local,
                false,
                false,
            )
            .map(|mut value| {
                if let Some(map) = value.as_object_mut()
                    && map.get("warning").is_none_or(Value::is_null)
                {
                    map.insert(
                        "warning".to_owned(),
                        json!("Review selection carefully; credentials and runtime secrets are excluded."),
                    );
                }
                LocalReply::ImportPreview(value)
            });
            Some(data_reply(preview))
        }
        LocalRequest::ImportHome {
            source,
            destination,
            local,
            acknowledge,
            open_pr,
        } => {
            orbist_trace::event!("home.import_apply", "local": *local, "open_pr": *open_pr);
            let target = if destination.trim().is_empty() {
                data.join(format!("imported-home-{now_ms}"))
            } else {
                let candidate = PathBuf::from(destination.trim());
                if candidate.is_absolute() {
                    candidate
                } else {
                    data.join(candidate)
                }
            };
            let result = orbist_engine::setup::import::migrate(
                Path::new(source),
                &target,
                *local,
                true,
                *acknowledge,
            )
            .map(|mut value| {
                if *open_pr && let Some(map) = value.as_object_mut() {
                    map.insert("pr_requested".to_owned(), json!(true));
                }
                LocalReply::Output(value)
            });
            Some(data_reply(result))
        }
        _ => None,
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) fn answer(
    home: &mut Coordinator,
    data: &std::path::Path,
    request: LocalRequest,
) -> LocalReply {
    orbist_trace::skip!("Carries the user's settings answer, which must stay out of the trace");
    if let Some(reply) = data_request(home, &request) {
        return reply;
    }
    if let Some(reply) = fleet_reply(home, data, &request) {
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
        other => return work_request(home, data, other),
    };
    done.map_or_else(
        |reason| LocalReply::Refused { reason },
        |()| LocalReply::Done,
    )
}
