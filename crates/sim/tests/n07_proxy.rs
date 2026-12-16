#[path = "support/home.rs"]
mod home;
#[allow(dead_code)]
#[path = "support/optimization.rs"]
mod optimization;
use optimization::*;
use orbist_engine::{
    desktop::Journal,
    execution::{self, Source, ToolServer, system1_totals},
};
use orbist_headless::testing;
use orbist_protocol::LocalReply;
use orbist_system1::{Config, HookEvent, Overrides, savings};
use serde_json::json;

fn line() -> String {
    json!({"jsonrpc":"2.0","id":1,"result":{"tools":[
        {"name":"extra","inputSchema":{"padding":"x".repeat(200)}},
        {"name":"system1_requery","inputSchema":{}}
    ]}})
    .to_string()
}

#[test]
fn record_only_savings_the_service_recomputes() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut worker = home::home(dir.path(), "worker")?;
    let cwd = std::env::current_dir()?;
    let scope = project(&mut worker, &cwd)?;
    let mut limits = Config::default().limits;
    limits.schema_bytes = 1;
    enable(
        dir.path(),
        &mut worker,
        &scope,
        &Overrides {
            standalone: Some(true),
            prune: Some(true),
            limits: Some(limits),
            ..Overrides::default()
        },
    )?;
    execution::permit(
        &mut Journal(&mut worker),
        "mcp.launch",
        orbist_policy::Permission::Allow,
    )?;
    let actions = ToolServer {
        program: cwd.join("tools").display().to_string(),
        arguments: vec![],
    };
    let event = HookEvent {
        harness: "mcp".into(),
        event: "launch".into(),
        session: "proxy".into(),
        operation: "list".into(),
        cwd: cwd.canonicalize()?.display().to_string(),
        payload: json!({"server":actions.program,"digest":"a".repeat(64)}),
    };
    let original = line();
    let honest = json!({"line":original,"called":[],"context":""});
    let inflated = json!({"before":9_000_000,"after":1,"saved":8_999_999});
    let unprunable = json!({"line":json!({"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"system1_requery","inputSchema":{}}]}}).to_string(),"called":[],"context":""});
    let delivered = |claim| ("delivered", "claim", claim);
    let replies = testing::proxy(
        &mut worker,
        &actions,
        dir.path(),
        event.clone(),
        &[
            delivered(inflated),
            delivered(unprunable),
            delivered(honest.clone()),
            delivered(honest),
        ],
    );
    assert_eq!(
        replies,
        [None, None, Some(LocalReply::Done), None],
        "forged, unreduced and replayed claims must not be recorded"
    );
    let totals = system1_totals(&Journal(&mut worker), 0..u64::MAX, Some(Source::Proxy))?;
    let kept = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"system1_requery","inputSchema":{}}]}}).to_string();
    let verified = savings(&original, &kept);
    assert_eq!((totals.deliveries, totals.saved), (1, verified.saved));
    assert!(totals.saved > 0 && totals.saved < 9_000_000);
    Ok(())
}

#[test]
fn compact_tool_call_text_and_requery_the_original() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut worker = home::home(dir.path(), "worker")?;
    let cwd = std::env::current_dir()?;
    let scope = project(&mut worker, &cwd)?;
    let mut limits = Config::default().limits;
    limits.output_bytes = 128;
    enable(
        dir.path(),
        &mut worker,
        &scope,
        &Overrides {
            standalone: Some(true),
            compress: Some(true),
            limits: Some(limits),
            ..Overrides::default()
        },
    )?;
    execution::permit(
        &mut Journal(&mut worker),
        "mcp.launch",
        orbist_policy::Permission::Allow,
    )?;
    let actions = ToolServer {
        program: cwd.join("tools").display().to_string(),
        arguments: vec![],
    };
    let event = HookEvent {
        harness: "mcp".into(),
        event: "launch".into(),
        session: "proxy".into(),
        operation: "list".into(),
        cwd: cwd.canonicalize()?.display().to_string(),
        payload: json!({"server":actions.program,"digest":"a".repeat(64)}),
    };
    let original = format!("{}error: boom at a.rs:1\n", "ok: step\n".repeat(400));
    let short = "ok";
    let replies = testing::proxy(
        &mut worker,
        &actions,
        dir.path(),
        event,
        &[
            ("result", "short", json!({"text": short})),
            ("result", "call-1", json!({"text": original})),
        ],
    );
    assert_eq!(replies[0], Some(LocalReply::Done));
    let Some(LocalReply::Output(reply)) = &replies[1] else {
        anyhow::bail!("not compacted: {replies:?}");
    };
    let reduced = reply["text"].as_str().unwrap_or_default();
    assert!(reduced.len() < original.len() / 4);
    assert!(reduced.contains("error: boom at a.rs:1"));
    let handle = reduced
        .split_once("[system1_requery ")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(h, _)| orbist_system1::Handle(h.into()))
        .ok_or_else(|| anyhow::anyhow!("no handle"))?;
    let LocalReply::System1Page(page) =
        testing::requery(&mut worker, dir.path(), &handle, 0, 65536)
    else {
        anyhow::bail!("requery refused");
    };
    assert!(
        page.bytes
            .windows(original.len())
            .any(|w| w == original.as_bytes())
    );
    let totals = system1_totals(&Journal(&mut worker), 0..u64::MAX, Some(Source::Proxy))?;
    assert_eq!(totals.deliveries, 1);
    assert_eq!(totals.saved, savings(&original, reduced).saved);
    Ok(())
}
