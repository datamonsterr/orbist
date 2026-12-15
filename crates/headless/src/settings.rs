use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};

use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::{
    desktop::{self, Journal},
    execution, work,
};
use orbist_fleet::Coordinator;
use orbist_protocol::{AccountAction, LocalReply, LocalRequest, NodeKey, SettingsChange};
use orbist_store::{Record, Scope};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::view::PRINCIPAL;

type Outcome = Result<(), String>;

#[allow(clippy::needless_pass_by_value)]
fn text(error: impl ToString) -> String {
    error.to_string()
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(text)
}

fn scoped(home: &Coordinator, scope: Scope) -> Result<(String, Vec<Record>), String> {
    let records = home.records(scope).map_err(text)?;
    let mut hasher = DefaultHasher::new();
    serde_json::to_vec(&records)
        .map_err(text)?
        .hash(&mut hasher);
    Ok((format!("{:016x}", hasher.finish()), records))
}

fn records(home: &Coordinator, scope: String) -> Result<LocalReply, String> {
    let (revision, records) = scoped(home, decode(Value::String(scope))?)?;
    let records = records
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()
        .map_err(text)?;
    Ok(LocalReply::Records { revision, records })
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

fn apply(home: &mut Coordinator, revision: &str, change: SettingsChange) -> Outcome {
    if scoped(home, Scope::Engine)?.0 != revision {
        return Err("the settings changed since they were read".to_owned());
    }
    match change {
        SettingsChange::AddProject { folder, goal } => add_project(home, &folder, &goal),
        SettingsChange::RemoveProject { id } => {
            let id = ProjectId(id);
            let shown = work::removal_scope(home, id).map_err(text)?;
            work::remove_project(home, id, &shown).map_err(text)?;
            Ok(())
        }
        SettingsChange::SaveProject { id, settings } => {
            desktop::save_project(home, ProjectId(id), &decode(settings)?).map_err(text)
        }
        SettingsChange::SelectModel {
            slot,
            harness,
            model,
        } => execution::select_model(&mut Journal(home), &slot, decode(harness)?, &decode(model)?)
            .map(drop)
            .map_err(text),
        SettingsChange::SaveRule { rule } => desktop::save_rule(home, &decode(rule)?)
            .map(drop)
            .map_err(text),
        SettingsChange::RemoveRule { id } => desktop::remove_rule(home, id).map_err(text),
        SettingsChange::EnableRunbook {
            project,
            name,
            enabled,
        } => work::enable_runbook(home, ProjectId(project), &name, enabled)
            .map(drop)
            .map_err(text),
        SettingsChange::ApproveProposal { name, wording } => {
            desktop::approve_proposal(home, &name, wording.as_deref()).map_err(text)
        }
        SettingsChange::DismissProposal { name } => {
            desktop::dismiss_proposal(home, &name).map_err(text)
        }
        SettingsChange::RemoveJob { scope, pid } => {
            desktop::remove_job(home, &scope, pid).map_err(text)
        }
    }
}

fn follow(home: &mut Coordinator, target: NavigationTarget, task: &str, notice: &str) -> Outcome {
    let link = work::Link {
        target,
        task,
        notice,
    };
    work::follow(home, PRINCIPAL, &link).map_err(|refusal| format!("{refusal:?}"))
}

pub(crate) fn answer(home: &mut Coordinator, request: LocalRequest) -> LocalReply {
    let done = match request {
        LocalRequest::Records { scope } => {
            return records(home, scope).unwrap_or_else(|reason| LocalReply::Refused { reason });
        }
        LocalRequest::Apply { revision, change } => apply(home, &revision, change),
        LocalRequest::Follow {
            target,
            task,
            notice,
        } => follow(home, target, &task, &notice),
        LocalRequest::Revoke { node } => home
            .revoke(&NodeKey(node))
            .map_err(|refusal| format!("{refusal:?}")),
        LocalRequest::SaveSecret { name, use_note } => desktop::save_secret(
            home,
            &desktop::Secret {
                name,
                use_note,
                protected: true,
            },
        )
        .map_err(text),
        LocalRequest::RemoveSecret { name } => desktop::remove_secret(home, &name).map_err(text),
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
        other => Err(format!("{other:?} is not a settings request")),
    };
    done.map_or_else(
        |reason| LocalReply::Refused { reason },
        |()| LocalReply::Done,
    )
}
