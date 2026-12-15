use orbist_engine::{
    desktop::{self, Journal},
    execution::system1,
};
use orbist_fleet::{Coordinator, Liveness};
use orbist_protocol::{LocalReply, LocalRequest, NodeKey, Role};
use orbist_system1::Scope;

fn refused() -> LocalReply {
    LocalReply::Refused {
        reason: "System 1 request unavailable".into(),
    }
}

#[must_use]
pub fn settings(home: &mut Coordinator, request: &LocalRequest) -> LocalReply {
    let (LocalRequest::ReadSystem1 { scope } | LocalRequest::EditSystem1 { scope, .. }) = request
    else {
        return refused();
    };
    let (Scope::Computer { machine } | Scope::Project { machine, .. }) = scope;
    let local = machine == &home.identity().device_name;
    if machine.is_empty()
        || machine.len() > 256
        || (!local
            && !home
                .status(&NodeKey(machine.clone()), home.now())
                .is_some_and(|s| s.role == Role::Worker && s.liveness != Liveness::Revoked))
    {
        return refused();
    }
    if let Scope::Project { project, .. } = scope
        && !desktop::projects(home).is_ok_and(|ps| {
            ps.iter()
                .any(|p| p.id.0.to_string() == *project && p.folder.is_dir())
        })
    {
        return refused();
    }
    let mut journal = Journal(home);
    if let LocalRequest::EditSystem1 {
        revision,
        computer_revision,
        overrides,
        ..
    } = request
    {
        match system1::edit(
            &mut journal,
            scope,
            *revision,
            *computer_revision,
            overrides,
            local,
        ) {
            Ok(Ok(snapshot)) => LocalReply::System1(snapshot),
            Ok(Err(snapshot)) => LocalReply::System1Conflict(snapshot),
            Err(_) => refused(),
        }
    } else {
        system1::read(&journal, scope).map_or_else(|_| refused(), LocalReply::System1)
    }
}

use crate::view;
use orbist_engine::execution::{
    self, Keyring,
    spill::{self, Owner, Spills},
};
use orbist_system1::{Handle, HookEvent, HookResult, Output, Page, Snapshot, SpillStore};
use serde_json::Value;
use std::path::{Path, PathBuf};
const QUOTA: u64 = 64 << 20;
const RETENTION: u64 = 86_400_000;

struct Bound {
    task: String,
    owner: Owner,
    directory: PathBuf,
    harness: String,
    snapshot: Snapshot,
}

fn bound(home: &mut Coordinator, session: &str, operation: &str) -> Option<Bound> {
    if [session, operation]
        .iter()
        .any(|id| id.is_empty() || id.len() > 256 || id.chars().any(char::is_control))
    {
        return None;
    }
    let mut matches = desktop::runs(home).ok()?.into_iter().filter(|r| {
        execution::agent_session(&Journal(home), &r.task)
            .ok()
            .flatten()
            .is_some_and(|held| {
                held.account == r.account
                    && held.session == session
                    && held.confirmed.as_deref() == Some(session)
            })
    });
    let run = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let task = desktop::task_of(home, &run.task).ok()??;
    let machine = home.identity().device_name.clone();
    let (scope, project) = match task.target {
        orbist_domain::projects::NavigationTarget::Project(id) => (
            Scope::Project {
                machine: machine.clone(),
                project: id.0.to_string(),
            },
            id.0.to_string(),
        ),
        orbist_domain::projects::NavigationTarget::Global => (
            Scope::Computer {
                machine: machine.clone(),
            },
            "global".to_owned(),
        ),
    };
    let snapshot = system1::read(&Journal(home), &scope).ok()?;
    let policy = execution::policy_revision(&Journal(home), "system1_requery").ok()?;
    let user = orbist_engine::work::spec_digest(
        &serde_json::to_string(&(
            &home.identity().node_key,
            &run.account,
            &run.task,
            policy,
            snapshot.computer_revision,
        ))
        .ok()?,
    );
    let owner = Owner {
        user,
        machine,
        project,
        session: session.to_owned(),
        operation: operation.to_owned(),
        revision: snapshot.applied_revision,
    };
    Some(Bound {
        owner,
        task: run.task,
        directory: run.directory,
        harness: run.provider,
        snapshot,
    })
}

fn optimize(home: &mut Coordinator, data: &Path, event: &HookEvent) -> Option<HookResult> {
    let b = bound(home, &event.session, &event.operation)?;
    let config = &b.snapshot.effective;
    if !config.standalone
        || event.harness != b.harness
        || b.directory.canonicalize().ok()? != Path::new(&event.cwd)
        || event.payload.get("machine").is_some()
        || event.payload.get("project").is_some()
    {
        return None;
    }
    let field = match (event.harness.as_str(), event.event.as_str()) {
        ("claude" | "codex", "UserPromptSubmit") => {
            let prompt = event.payload.get("prompt")?.as_str()?;
            let bank = config
                .skills
                .then(|| system1::bank(data, &b.snapshot.scope))
                .flatten();
            let append = execution::system1_context(config, bank.as_ref(), prompt, "");
            return Some(if append.is_empty() || prompt.contains(&append) {
                HookResult::Unchanged
            } else {
                HookResult::Append(append)
            });
        }
        ("claude", "PostToolUse") => "tool_response",
        ("opencode", "execute.after") if event.payload.get("error").is_none() => "result",
        _ => return Some(HookResult::Unchanged),
    };
    if !config.compress {
        return Some(HookResult::Unchanged);
    }
    let Some(text) = event.payload.get(field).and_then(Value::as_str) else {
        return Some(HookResult::Unchanged);
    };
    if text.len() <= config.limits.output_bytes as usize {
        return Some(HookResult::Unchanged);
    }
    let now = view::millis();
    let key = spill::device_key(&Keyring, true).ok()?;
    let root = data.join("system1-spills");
    let mut store = Spills::new(
        &root,
        key,
        b.owner,
        now,
        now.saturating_add(RETENTION),
        QUOTA,
    );
    let original = Output {
        stdout: text.as_bytes().to_vec(),
        stderr: vec![],
        exit: None,
    };
    let (reduced, handle) = spill::compact(&mut store, &original, config.limits.output_bytes, None);
    handle?;
    Some(HookResult::Replace(Value::String(
        String::from_utf8(reduced.stdout).ok()?,
    )))
}

pub(crate) fn hook(home: &mut Coordinator, data: &Path, event: &HookEvent) -> LocalReply {
    optimize(home, data, event).map_or_else(refused, LocalReply::System1Hook)
}

fn read_page(
    home: &mut Coordinator,
    data: &Path,
    agent: Option<&str>,
    handle: &Handle,
    offset: u64,
    limit: u32,
) -> Option<Page> {
    let root = data.join("system1-spills");
    let now = view::millis();
    let key = spill::device_key(&Keyring, false).ok()?;
    let owner = spill::owner(&root, &key, handle, now, QUOTA).ok()?;
    let b = bound(home, &owner.session, &owner.operation)?;
    if b.owner != owner || !b.snapshot.effective.compress {
        return None;
    }
    let store = Spills::new(&root, key, owner, now, now, QUOTA);
    if let Some(agent) = agent {
        if agent != b.task {
            return None;
        }
        return store.model_page(handle, offset, limit).ok();
    }
    store.read(handle, offset, limit).ok()
}
pub(crate) fn requery(
    home: &mut Coordinator,
    data: &Path,
    handle: &Handle,
    offset: u64,
    limit: u32,
) -> LocalReply {
    read_page(home, data, None, handle, offset, limit).map_or_else(refused, LocalReply::System1Page)
}
pub(crate) fn tool(home: &mut Coordinator, data: &Path, agent: &str, args: Value) -> LocalReply {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        handle: Handle,
        offset: u64,
        limit: u32,
    }
    let Ok(q) = serde_json::from_value::<Query>(args) else {
        return refused();
    };
    read_page(home, data, Some(agent), &q.handle, q.offset, q.limit)
        .and_then(|p| serde_json::to_value(p).ok())
        .map_or_else(refused, LocalReply::Output)
}
