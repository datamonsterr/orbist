use orbist_engine::{
    desktop::Journal,
    execution::{self, system1},
    work,
};
use orbist_fleet::Coordinator;
use orbist_headless::testing;
use orbist_system1::*;
use serde_json::json;
use std::path::Path;
#[path = "../../../engine/tests/system1/token.rs"]
pub mod token;

pub fn project(home: &mut Coordinator, path: &Path) -> anyhow::Result<Scope> {
    let id = work::register(home, &path.canonicalize()?, &[])?;
    work::finish_setup(home, id)?;
    Ok(Scope::Project {
        machine: home.identity().device_name.clone(),
        project: id.0.to_string(),
    })
}
pub fn bank() -> Bank {
    Bank {
        version: 1,
        skills: ["rust", "python"]
            .map(|name| Skill {
                id: name.into(),
                category: name.into(),
                description: format!("Run {name} tests"),
                keywords: vec![name.into()],
            })
            .into(),
    }
}
pub fn hook(home: &mut Coordinator, data: &Path) -> anyhow::Result<String> {
    let input = serde_json::to_vec(
        &json!({"session_id":"shell","cwd":std::env::current_dir()?,"prompt":"rust review","turn_id":"turn"}),
    )?;
    let reply = testing::prompt_hook(home, data, "codex", &input)
        .ok_or_else(|| anyhow::anyhow!("hook unavailable"))?;
    Ok(reply["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
        .into())
}
pub fn proxy(home: &mut Coordinator, data: &Path, folder: &Path) -> anyhow::Result<Vec<String>> {
    execution::permit(
        &mut Journal(home),
        "mcp.launch",
        orbist_policy::Permission::Allow,
    )?;
    let actions = execution::ToolServer {
        program: folder.join("tools").display().to_string(),
        arguments: vec![],
    };
    let event = HookEvent {
        harness: "mcp".into(),
        event: "launch".into(),
        session: "proxy".into(),
        operation: "list".into(),
        cwd: folder.canonicalize()?.display().to_string(),
        payload: json!({"server":actions.program,"digest":"a".repeat(64)}),
    };
    let line=json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"extra","inputSchema":{}},{"name":"system1_requery","inputSchema":{}}]}}).to_string();
    let response = testing::discovery(home, data, &actions, event, &line)
        .ok_or_else(|| anyhow::anyhow!("proxy unavailable"))?;
    let data: serde_json::Value = serde_json::from_str(&response)?;
    Ok(data["result"]["tools"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing tools"))?
        .iter()
        .map(|v| v["name"].as_str().unwrap_or_default().into())
        .collect())
}
pub fn enable(
    data: &Path,
    home: &mut Coordinator,
    scope: &Scope,
    overrides: &Overrides,
) -> anyhow::Result<Snapshot> {
    let mut journal = Journal(home);
    token::provision(data)?;
    let old = system1::read(&journal, scope)?;
    system1::edit(
        &mut journal,
        scope,
        old.revision,
        old.computer_revision,
        &Overrides {
            enabled: Some(true),
            ..overrides.clone()
        },
        Some(data),
    )?
    .map_err(|_| anyhow::anyhow!("edit conflict"))
}

#[cfg(unix)]
#[allow(dead_code)]
pub fn managed(
    home: &mut Coordinator,
    data: &Path,
    scope: &Scope,
    request: &str,
) -> anyhow::Result<Vec<String>> {
    Ok(spawning(home, data, scope, request)?.0)
}

#[cfg(unix)]
pub fn spawning(
    home: &mut Coordinator,
    data: &Path,
    scope: &Scope,
    request: &str,
) -> anyhow::Result<(Vec<String>, Vec<String>)> {
    use orbist_domain::projects::{NavigationTarget, ProjectId};
    use orbist_engine::desktop;
    use orbist_protocol::{Capture, Command, RequestId};
    use std::{fs, os::unix::fs::PermissionsExt};
    let bin = data.join("bin");
    fs::create_dir_all(&bin)?;
    let driver = bin.join("claude");
    fs::write(&driver, "#!/bin/sh\necho 2.1.121\n")?;
    fs::set_permissions(&driver, fs::Permissions::from_mode(0o700))?;
    let programs = execution::Programs::confined(&bin, data);
    for name in ["so", "otherskill", "tokimi"] {
        assert!(programs.resolve(name).is_none());
    }
    let programs = programs.recording();
    let setup = desktop::Setup {
        data,
        programs: &programs,
    };
    let Scope::Project { project, .. } = scope else {
        anyhow::bail!("expected project")
    };
    let target = NavigationTarget::Project(ProjectId(project.parse()?));
    let command = Command::Ask {
        request: RequestId(request.into()),
        target,
        capture: Capture::Typed("rust review".into()),
    };
    let task = work::submit(home, "owner", &command)?
        .ok_or_else(|| anyhow::anyhow!("missing task"))?
        .task
        .0;
    desktop::queue_run(home, &task)?;
    desktop::choose_login(
        home,
        setup,
        &target.conversation().0,
        "Pinned:system-claude",
    )?;
    let mut order = desktop::prepare_runs(home, setup)?
        .pop()
        .ok_or_else(|| anyhow::anyhow!("missing launch"))?;
    order.serve_actions(&execution::ToolServer {
        program: bin.join("orbist").display().to_string(),
        arguments: vec!["mcp".into(), "--agent".into(), task.clone()],
    });
    let args = order.launch().arguments.clone();
    let spawned = programs.recorded();
    desktop::settle_run(
        home,
        setup,
        &task,
        Ok(execution::Turn {
            session: request.into(),
            reply: "ok".into(),
            tokens: 0,
        }),
    )?;
    Ok((args, spawned))
}
