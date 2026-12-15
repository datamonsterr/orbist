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
pub fn proxy(home: &mut Coordinator, folder: &Path) -> anyhow::Result<Vec<String>> {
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
    let response = testing::discovery(home, &actions, event, &line)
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
    home: &mut Coordinator,
    scope: &Scope,
    overrides: &Overrides,
) -> anyhow::Result<Snapshot> {
    let mut journal = Journal(home);
    let old = system1::read(&journal, scope)?;
    system1::edit(
        &mut journal,
        scope,
        old.revision,
        old.computer_revision,
        overrides,
        true,
    )?
    .map_err(|_| anyhow::anyhow!("edit conflict"))
}
