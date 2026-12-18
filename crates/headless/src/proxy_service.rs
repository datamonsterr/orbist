use orbist_engine::{
    desktop::{self, Journal},
    execution::{self, ToolServer},
};
use orbist_fleet::Coordinator;
use orbist_protocol::LocalReply;
use orbist_system1::HookEvent;
use orbist_system1::{PrunePolicy, Scope, savings};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

const CLAIM: usize = 2_097_152;

struct Session {
    scope: Scope,
    operation: execution::Operation,
    managed: bool,
    directory: PathBuf,
    last: u64,
}

#[derive(Default)]
pub(crate) struct Proxies(HashMap<String, Session>);

fn launch(
    home: &mut Coordinator,
    data: &Path,
    actions: &ToolServer,
    event: &HookEvent,
) -> Option<Session> {
    orbist_trace::skip!(
        "Starts the proxy listener; the proxy request handler owns later decisions"
    );
    let machine = home.identity().device_name.clone();
    let cwd = Path::new(&event.cwd);
    let managed = event.payload.get("argv").is_some();
    let (scope, account) = if let Some(argv) = event.payload.get("argv") {
        let argv: Vec<String> = serde_json::from_value(argv.clone()).ok()?;
        let task = argv.last()?;
        let mut expected = actions.clone();
        expected.arguments.extend(["--agent".into(), task.clone()]);
        if !expected.matches_argv(&argv) {
            return None;
        }
        let run = desktop::runs(home)
            .ok()?
            .into_iter()
            .find(|r| r.task == *task && r.state == desktop::RunState::Working)?;
        if run.directory.canonicalize().ok()? != cwd {
            return None;
        }
        crate::tools::offered(home, task).ok()?;
        let scope = match desktop::task_of(home, task).ok()??.target {
            orbist_domain::projects::NavigationTarget::Project(id) => Scope::Project {
                machine: machine.clone(),
                project: id.0.to_string(),
            },
            orbist_domain::projects::NavigationTarget::Global => Scope::Computer {
                machine: machine.clone(),
            },
        };
        execution::system1::active(&Journal(home), &scope, data)?;
        (scope, run.account)
    } else {
        let project = desktop::all_projects(home)
            .ok()?
            .into_iter()
            .find(|p| p.folder == cwd && p.folder.canonicalize().is_ok_and(|p| p == cwd))?
            .id
            .0
            .to_string();
        let scope = Scope::Project {
            machine: machine.clone(),
            project: project.clone(),
        };
        let snapshot = execution::system1::active(&Journal(home), &scope, data)?;
        if !snapshot.effective.standalone {
            return None;
        }
        let server = event.payload["server"].as_str()?;
        let digest = event.payload["digest"].as_str()?;
        if digest.len() != 64
            || !digest.bytes().all(|b| b.is_ascii_hexdigit())
            || !Path::new(server).is_absolute()
            || server.len() > 4096
            || server.chars().any(char::is_control)
        {
            return None;
        }
        if !desktop::approve_proxy(
            home,
            &project,
            &event.cwd,
            server,
            digest,
            snapshot.applied_revision,
        )
        .ok()?
        {
            return None;
        }
        (scope, "standalone-mcp".to_owned())
    };
    let project = match &scope {
        Scope::Project { project, .. } => project.clone(),
        Scope::Computer { .. } => "global".into(),
    };
    let operation = execution::Operation {
        machine,
        project,
        account,
        session: event.session.clone(),
        operation: String::new(),
        source: execution::Source::Proxy,
        timestamp: 0,
        revision: 0,
    };
    Some(Session {
        scope,
        operation,
        managed,
        directory: cwd.to_owned(),
        last: crate::view::millis(),
    })
}

fn prune_policy(max_bytes: u32) -> PrunePolicy {
    PrunePolicy {
        max_bytes,
        required: vec!["approval_request".into(), "system1_requery".into()],
        called: vec![],
    }
}

impl Proxies {
    pub(crate) fn handle(
        &mut self,
        home: &mut Coordinator,
        actions: &ToolServer,
        actions_data: &Path,
        event: &HookEvent,
    ) -> Option<LocalReply> {
        orbist_trace::skip!("Routes a proxy request whose payload must stay out of the trace");
        let now = crate::view::millis();
        if event.event == "launch" {
            self.0
                .retain(|_, s| now.saturating_sub(s.last) < 86_400_000);
            if self.0.len() >= 256
                || event.session.len() > 128
                || event.session.is_empty()
                || self.0.contains_key(&event.session)
            {
                return None;
            }
            self.0.insert(
                event.session.clone(),
                launch(home, actions_data, actions, event)?,
            );
            return Some(LocalReply::Done);
        }
        if event.event == "close" {
            self.0.remove(&event.session)?;
            return Some(LocalReply::Done);
        }
        let session = self.0.get_mut(&event.session)?;
        session.last = now;
        let snapshot = execution::system1::active(&Journal(home), &session.scope, actions_data)?;
        if !session.managed && !snapshot.effective.standalone {
            return None;
        }
        match event.event.as_str() {
            "policy" => {
                let config = snapshot.effective;
                if !config.prune {
                    return Some(LocalReply::Done);
                }
                session.operation.timestamp = now;
                session.operation.revision = snapshot.applied_revision;
                Some(LocalReply::Output(
                    serde_json::to_value(prune_policy(config.limits.schema_bytes)).ok()?,
                ))
            }
            "delivered"
                if session.operation.timestamp != 0
                    && snapshot.effective.prune
                    && session.operation.revision == snapshot.applied_revision =>
            {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Claim {
                    line: String,
                    called: Vec<String>,
                    context: String,
                }
                let claim: Claim = serde_json::from_value(event.payload.clone()).ok()?;
                if claim.line.len() > CLAIM
                    || claim.called.len() > 4096
                    || claim.context.len() > 4096
                {
                    return None;
                }
                let mut policy = prune_policy(snapshot.effective.limits.schema_bytes);
                policy.called = claim.called;
                let msg = serde_json::from_str(&claim.line).ok()?;
                let line = format!("{}\n", claim.line);
                let reduced = crate::proxy::reduce(&line, &msg, &policy, &claim.context)?;
                let verified = savings(&claim.line, reduced.trim_end_matches(['\r', '\n']));
                if verified.saved == 0 {
                    return None;
                }
                session.operation.operation.clone_from(&event.operation);
                let receipt = execution::System1Receipt::Delivery {
                    features: vec!["prune".into()],
                    estimator: "utf8-v1".into(),
                    savings: verified,
                };
                execution::record_system1(&mut Journal(home), &session.operation, &receipt).ok()?;
                session.operation.timestamp = 0;
                Some(LocalReply::Done)
            }
            "result" if !session.managed => {
                let text = event.payload["text"].as_str()?;
                if text.len() > CLAIM {
                    return None;
                }
                let reduced = crate::system1::compact_text(
                    home,
                    actions_data,
                    &session.directory,
                    &event.session,
                    &event.operation,
                    text,
                    &session.operation,
                );
                Some(reduced.map_or(LocalReply::Done, |text| {
                    LocalReply::Output(json!({"text": text}))
                }))
            }
            _ => None,
        }
    }
}
