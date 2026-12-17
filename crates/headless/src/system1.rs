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
pub fn settings(home: &mut Coordinator, data: &Path, request: &LocalRequest) -> LocalReply {
    orbist_trace::skip!("Reads system1 settings that can hold credentials");
    let (LocalRequest::ReadSystem1 { scope } | LocalRequest::EditSystem1 { scope, .. }) = request
    else {
        return refused();
    };
    let mut resolved;
    let scope = if matches!(request, LocalRequest::ReadSystem1 { .. }) {
        resolved = scope.clone();
        let (Scope::Computer { machine } | Scope::Project { machine, .. }) = &mut resolved;
        if machine == "This computer" {
            machine.clone_from(&home.identity().device_name);
        }
        &resolved
    } else {
        scope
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
            local.then_some(data),
        ) {
            Ok(Ok(snapshot)) => LocalReply::System1(snapshot),
            Ok(Err(snapshot)) => LocalReply::System1Conflict(snapshot),
            Err(error @ system1::Error::MissingToken) => LocalReply::Refused {
                reason: error.to_string(),
            },
            Err(_) => refused(),
        }
    } else {
        system1::read(&journal, scope).map_or_else(|_| refused(), LocalReply::System1)
    }
}

use crate::view;
use orbist_engine::execution::{
    self, DeviceVault,
    provider::{Session, with_chain},
    spill::{self, Owner, Spills},
};
use orbist_system1::{Handle, HookEvent, HookResult, Output, Page, Snapshot, SpillStore};
use serde_json::Value;
use std::path::{Path, PathBuf};
const QUOTA: u64 = 64 << 20;
const RETENTION: u64 = 86_400_000;

struct Bound {
    task: String,
    account: String,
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
        account: run.account,
        directory: run.directory,
        harness: run.provider,
        snapshot,
    })
}

impl Bound {
    fn session<'a>(&'a self, data: &'a Path, event: &'a HookEvent) -> Session<'a> {
        Session {
            data,
            snapshot: &self.snapshot,
            source: if event.payload.get("managed_task").is_some() {
                execution::Source::Managed
            } else {
                execution::Source::Hook
            },
            session: &self.owner.session,
            operation: &self.owner.operation,
            deadline_ms: 600,
        }
    }
}

fn standalone(
    home: &mut Coordinator,
    data: &Path,
    session: &str,
    operation: &str,
    harness: &str,
    directory: &Path,
) -> Option<Bound> {
    orbist_trace::skip!("Builds standalone system1 configuration that can hold credentials");
    if !matches!(harness, "claude" | "codex" | "opencode" | "mcp")
        || [session, operation]
            .iter()
            .any(|id| id.trim().is_empty() || id.len() > 256 || id.chars().any(char::is_control))
    {
        return None;
    }
    let mut matches = desktop::projects(home)
        .ok()?
        .into_iter()
        .filter(|p| p.folder == directory && p.folder.canonicalize().is_ok_and(|p| p == directory));
    let project = matches.next()?.id.0.to_string();
    if matches.next().is_some() {
        return None;
    }
    let machine = home.identity().device_name.clone();
    let scope = Scope::Project {
        machine: machine.clone(),
        project: project.clone(),
    };
    let snapshot = system1::active(&Journal(home), &scope, data)?;
    if !snapshot.effective.standalone {
        return None;
    }
    let account = format!("standalone-{harness}");
    let policy = execution::policy_revision(&Journal(home), "system1_requery").ok()?;
    let user = orbist_engine::work::spec_digest(
        &serde_json::to_string(&(
            &home.identity().node_key,
            &account,
            directory,
            policy,
            snapshot.computer_revision,
        ))
        .ok()?,
    );
    let owner = Owner {
        user,
        machine,
        project,
        session: session.into(),
        operation: operation.into(),
        revision: snapshot.applied_revision,
    };
    Some(Bound {
        task: String::new(),
        account,
        owner,
        directory: directory.into(),
        harness: harness.into(),
        snapshot,
    })
}

fn binding(home: &mut Coordinator, data: &Path, event: &HookEvent) -> Option<Bound> {
    orbist_trace::skip!("Reads the system1 binding that can hold credentials");
    let cwd = Path::new(&event.cwd);
    let payload = event.payload.as_object()?;
    if payload.keys().any(|k| {
        !matches!(
            k.as_str(),
            "managed_task" | "prompt" | "tool_response" | "result" | "turn_id"
        )
    }) {
        return None;
    }
    if let Some(b) = bound(home, &event.session, &event.operation) {
        if b.directory.canonicalize().ok()? != cwd
            || b.harness != event.harness
            || !execution::provider::available(data, &b.snapshot.effective)
        {
            return None;
        }
        match payload.get("managed_task") {
            Some(id)
                if id == &b.task
                    && desktop::runs(home)
                        .ok()?
                        .iter()
                        .any(|r| r.task == b.task && r.state == desktop::RunState::Working) => {}
            None if b.snapshot.effective.standalone => {}
            _ => return None,
        }
        return Some(b);
    }
    if payload.contains_key("managed_task") {
        return None;
    }
    let b = standalone(
        home,
        data,
        &event.session,
        &event.operation,
        &event.harness,
        cwd,
    )?;
    let field = match (event.harness.as_str(), event.event.as_str()) {
        ("claude" | "codex", "UserPromptSubmit") => "prompt",
        ("opencode", "execute.after") => "result",
        ("claude", "PostToolUse") => "tool_response",
        _ => return None,
    };
    if !payload.contains_key(field) {
        return None;
    }
    system1::bind_hook(
        &mut Journal(home),
        &b.snapshot.scope,
        &event.harness,
        &event.session,
    )
    .ok()?
    .then_some(b)
}

fn optimize(
    home: &mut Coordinator,
    b: &Bound,
    data: &Path,
    event: &HookEvent,
    allows_network: bool,
) -> Option<HookResult> {
    let config = &b.snapshot.effective;
    let field = match (event.harness.as_str(), event.event.as_str()) {
        ("claude" | "codex", "UserPromptSubmit") => {
            if event.payload.get("managed_task").is_some() {
                return Some(HookResult::Unchanged);
            }
            let prompt = event.payload.get("prompt")?.as_str()?;
            let bank = config
                .skills
                .then(|| system1::bank(data, &b.snapshot.scope))
                .flatten();
            let append = if allows_network {
                bank.as_ref().and_then(|bank| {
                    with_chain(home, &b.session(data, event), |chain| {
                        chain.instructions(bank, prompt, "")
                    })
                })
            } else {
                orbist_trace::event!("network.blocked", "surface": "provider", "mode": "offline");
                None
            }
            .unwrap_or_else(|| execution::system1_context(config, bank.as_ref(), prompt, ""));
            return Some(if append.is_empty() || prompt.contains(&append) {
                HookResult::Unchanged
            } else {
                HookResult::Append(append)
            });
        }
        ("claude", "PostToolUse") => "tool_response",
        ("opencode", "execute.after") => "result",
        _ => return Some(HookResult::Unchanged),
    };
    if !config.compress {
        return Some(HookResult::Unchanged);
    }
    let response = &event.payload[field];
    let (stdout, stderr) = if let Some(text) = response.as_str() {
        (text, "")
    } else if field == "tool_response"
        && response["isImage"] != true
        && response["interrupted"] != true
    {
        (response["stdout"].as_str()?, response["stderr"].as_str()?)
    } else {
        return Some(HookResult::Unchanged);
    };
    if stdout.len() + stderr.len() <= config.limits.output_bytes as usize {
        return Some(HookResult::Unchanged);
    }
    let now = view::millis();
    let key = spill::device_key(&DeviceVault::new(data), true).ok()?;
    let root = data.join("system1-spills");
    let mut store = Spills::new(
        &root,
        key,
        b.owner.clone(),
        now,
        now.saturating_add(RETENTION),
        QUOTA,
    );
    let spans = if allows_network {
        original(response).and_then(|output| {
            with_chain(home, &b.session(data, event), |chain| {
                chain.extraction(&output)
            })
            .flatten()
        })
    } else {
        orbist_trace::event!("network.blocked", "surface": "provider", "mode": "offline");
        None
    };
    replace(
        &mut store,
        response,
        config.limits.output_bytes,
        spans.as_deref(),
    )
}

fn original(response: &Value) -> Option<Output> {
    let stdout = response.as_str().or_else(|| response["stdout"].as_str())?;
    let stderr = response["stderr"].as_str().unwrap_or_default();
    Some(Output {
        stdout: stdout.as_bytes().to_vec(),
        stderr: stderr.as_bytes().to_vec(),
        exit: None,
    })
}

fn replace(
    store: &mut impl SpillStore,
    response: &Value,
    limit: u32,
    spans: Option<&[std::ops::Range<u32>]>,
) -> Option<HookResult> {
    let original = original(response)?;
    let (reduced, handle) = spill::compact(store, &original, limit, spans);
    handle?;
    let text = Value::String(String::from_utf8(reduced.stdout).ok()?);
    let result = if response.is_object() {
        let mut result = response.clone();
        result["stdout"] = text;
        result["stderr"] = Value::String(String::from_utf8(reduced.stderr).ok()?);
        result
    } else {
        text
    };
    Some(HookResult::Replace(result))
}

pub(crate) fn sweep(data: &Path) -> usize {
    spill::device_key(&DeviceVault::new(data), false).map_or(0, |key| {
        spill::sweep(&data.join("system1-spills"), &key, view::millis(), QUOTA)
    })
}

pub(crate) fn compact_text(
    home: &mut Coordinator,
    data: &Path,
    directory: &Path,
    session: &str,
    operation: &str,
    text: &str,
    base: &execution::Operation,
) -> Option<String> {
    orbist_trace::skip!("compact_text is a pure read over its arguments and records nothing");
    let b = standalone(home, data, session, operation, "mcp", directory)?;
    let config = &b.snapshot.effective;
    if !config.compress || text.len() <= config.limits.output_bytes as usize {
        return None;
    }
    let now = view::millis();
    let key = spill::device_key(&DeviceVault::new(data), true).ok()?;
    let root = data.join("system1-spills");
    let mut store = Spills::new(
        &root,
        key,
        b.owner.clone(),
        now,
        now.saturating_add(RETENTION),
        QUOTA,
    );
    let original = Output {
        stdout: text.as_bytes().to_vec(),
        stderr: Vec::new(),
        exit: None,
    };
    let event = HookEvent {
        harness: "mcp".into(),
        event: "result".into(),
        session: session.into(),
        operation: operation.into(),
        cwd: directory.to_str()?.into(),
        payload: Value::Null,
    };
    let spans = with_chain(home, &b.session(data, &event), |chain| {
        chain.extraction(&original)
    })
    .flatten();
    let (reduced, handle) = spill::compact(
        &mut store,
        &original,
        config.limits.output_bytes,
        spans.as_deref(),
    );
    handle?;
    let delivered = format!(
        "{}{}",
        String::from_utf8(reduced.stdout).ok()?,
        String::from_utf8(reduced.stderr).ok()?
    );
    let op = execution::Operation {
        operation: operation.to_owned(),
        timestamp: now,
        revision: b.owner.revision,
        ..base.clone()
    };
    let receipt = execution::System1Receipt::Delivery {
        features: vec!["compress".into()],
        estimator: "utf8-v1".into(),
        savings: orbist_system1::savings(text, &delivered),
    };
    execution::record_system1(&mut Journal(home), &op, &receipt).ok()?;
    Some(delivered)
}

pub(crate) fn delivery_key(event: &HookEvent, result: &HookResult) -> Option<String> {
    Some(orbist_engine::work::spec_digest(
        &serde_json::to_string(&(event, result)).ok()?,
    ))
}

#[derive(Default)]
pub(crate) struct Deliveries(
    std::collections::HashMap<String, (execution::Operation, execution::System1Receipt)>,
);

impl Deliveries {
    fn process(
        &mut self,
        home: &mut Coordinator,
        data: &Path,
        event: &HookEvent,
        allows_network: bool,
    ) -> Option<LocalReply> {
        orbist_trace::skip!(
            "Processes system1 deliveries that carry prompts and tool output, so none of it is recorded"
        );
        let now = view::millis();
        self.0
            .retain(|_, (op, _)| now.saturating_sub(op.timestamp) < 5000);
        if event.event == "delivered" {
            let (op, receipt) = self.0.remove(event.payload.as_str()?)?;
            if op.session != event.session || op.operation != event.operation {
                return None;
            }
            execution::record_system1(&mut Journal(home), &op, &receipt).ok()?;
            return Some(LocalReply::Done);
        }
        let b = binding(home, data, event)?;
        let result = optimize(home, &b, data, event, allows_network)?;
        if event.operation != "unidentified"
            && self.0.len() < 256
            && result != HookResult::Unchanged
        {
            let (feature, before, after) = match &result {
                HookResult::Append(text) => {
                    let prompt = event.payload["prompt"].as_str()?;
                    (
                        "context",
                        event.payload["prompt"].to_string(),
                        Value::String(format!("{prompt}\n{text}")).to_string(),
                    )
                }
                HookResult::Replace(value) => (
                    "compress",
                    event
                        .payload
                        .get("tool_response")
                        .or_else(|| event.payload.get("result"))?
                        .to_string(),
                    value.to_string(),
                ),
                HookResult::Unchanged => return None,
            };
            let op = execution::Operation {
                machine: b.owner.machine,
                project: b.owner.project,
                account: b.account,
                session: b.owner.session,
                operation: b.owner.operation,
                source: if event.payload.get("managed_task").is_some() {
                    execution::Source::Managed
                } else {
                    execution::Source::Hook
                },
                timestamp: now,
                revision: b.owner.revision,
            };
            let receipt = execution::System1Receipt::Delivery {
                features: vec![feature.into()],
                estimator: "utf8-v1".into(),
                savings: orbist_system1::savings(&before, &after),
            };
            self.0.insert(delivery_key(event, &result)?, (op, receipt));
        }
        Some(LocalReply::System1Hook(result))
    }

    pub(crate) fn hook(
        &mut self,
        home: &mut Coordinator,
        data: &Path,
        event: &HookEvent,
    ) -> LocalReply {
        orbist_trace::skip!("Calls hook_with allowing network by default");
        self.hook_with(home, data, event, true)
    }

    pub(crate) fn hook_with(
        &mut self,
        home: &mut Coordinator,
        data: &Path,
        event: &HookEvent,
        allows_network: bool,
    ) -> LocalReply {
        orbist_trace::skip!("Delegates System 1 hook execution with network gate");
        self.process(home, data, event, allows_network)
            .unwrap_or_else(refused)
    }
}

fn read_page(
    home: &mut Coordinator,
    data: &Path,
    agent: Option<&str>,
    handle: &Handle,
    offset: u64,
    limit: u32,
) -> Option<Page> {
    orbist_trace::skip!(
        "read_page is a storage helper and its caller records the resulting transition"
    );
    let root = data.join("system1-spills");
    let now = view::millis();
    let key = spill::device_key(&DeviceVault::new(data), false).ok()?;
    let owner = spill::owner(&root, &key, handle, now, QUOTA).ok()?;
    let b = bound(home, &owner.session, &owner.operation).or_else(|| {
        if agent.is_some() {
            return None;
        }
        let directory = desktop::projects(home)
            .ok()?
            .into_iter()
            .find(|p| p.id.0.to_string() == owner.project)?
            .folder;
        ["claude", "opencode", "mcp"]
            .into_iter()
            .find_map(|harness| {
                standalone(
                    home,
                    data,
                    &owner.session,
                    &owner.operation,
                    harness,
                    &directory,
                )
                .filter(|b| b.owner == owner)
            })
    })?;
    if b.owner != owner
        || !b.snapshot.effective.compress
        || !execution::provider::available(data, &b.snapshot.effective)
    {
        return None;
    }
    let store = Spills::new(&root, key, owner, now, now, QUOTA);
    if let Some(agent) = agent {
        if agent != b.task {
            return None;
        }
        let scrubber = orbist_engine::execution::Scrubber::new(Vec::new()).ok()?;
        return store.model_page(handle, offset, limit, &scrubber).ok();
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn same_call_in_two_sessions_keeps_streams_and_handles_separate() {
        let root = tempfile::tempdir().unwrap();
        let compact = |session: &str| {
            let owner = Owner {
                user: "local".into(),
                machine: "desk".into(),
                project: session.into(),
                session: session.into(),
                operation: "same".into(),
                revision: 1,
            };
            let original = json!({"stdout":"ok: build\n".repeat(500),"stderr":"error: bad file","isImage":false,"interrupted":false});
            let mut store = Spills::new(root.path(), [9; 32], owner, 1, 100, QUOTA);
            let result = replace(&mut store, &original, 128, None).unwrap();
            let HookResult::Replace(value) = result else {
                unreachable!()
            };
            assert_eq!(value["interrupted"], false);
            assert_eq!(value["isImage"], false);
            assert_eq!(value["stderr"], original["stderr"]);
            let handle = value["stdout"]
                .as_str()
                .unwrap()
                .split_once("[system1_requery ")
                .unwrap()
                .1
                .split_once(']')
                .unwrap()
                .0;
            (store, Handle(handle.into()))
        };
        let (a, left) = compact("left");
        let (b, right) = compact("right");
        assert_ne!(left, right);
        assert!(a.read(&left, 0, 32).is_ok());
        assert!(b.read(&right, 0, 32).is_ok());
        assert!(a.read(&right, 0, 32).is_err());
        assert!(b.read(&left, 0, 32).is_err());
    }
}
