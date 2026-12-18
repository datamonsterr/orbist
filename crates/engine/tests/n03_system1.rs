#![allow(clippy::unwrap_used)]
#[allow(dead_code)]
mod support;

#[path = "system1/token.rs"]
mod token;
use std::path::Path;

use orbist_domain::projects::NavigationTarget;
use orbist_engine::{
    desktop::{self, Journal, Setup},
    execution::{
        self, AgentSession, Harness, Opening, Programs, SYSTEM1_SESSION_ENV, ToolServer,
        claude_hooks_config, codex_hooks_config, edit_setting, native_launch, opencode_bridge,
        setting, system1, write_opencode_bridge,
    },
    work,
};
use orbist_protocol::{Capture, Command, RequestId};
use orbist_store::Store;
use orbist_system1::{Config, Overrides, Scope, preset};
use serde_json::{Value, json};

#[test]
fn upgrade_decision_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("settings")).unwrap();
    edit_setting(&mut db, "decisions", 0, "existing").unwrap();
    let scope = Scope::Computer {
        machine: "desk".into(),
    };
    for _ in 0..2 {
        assert_eq!(
            system1::read(&db, &scope).unwrap().effective,
            Config::default()
        );
    }
    let name = system1::name(&scope);
    system1::edit(
        &mut db,
        &scope,
        0,
        0,
        &Overrides {
            terse: Some(true),
            ..Overrides::default()
        },
        Some(tmp.path()),
    )
    .unwrap()
    .unwrap();
    let legacy = system1::read(&db, &scope).unwrap();
    assert!(legacy.effective.terse);
    assert!(!legacy.effective.enabled);
    token::provision(tmp.path()).unwrap();
    assert!(system1::active(&db, &scope, tmp.path()).is_none());
    assert_eq!(
        execution::system1_context(&legacy.effective, None, "task", "original"),
        "original"
    );
    edit_setting(&mut db, &name, 1, r#"{"version":2,"unknown":"value"}"#).unwrap();
    let future = setting(&db, &name).unwrap();
    assert!(system1::read(&db, &scope).unwrap().effective.terse);
    assert!(
        system1::edit(
            &mut db,
            &scope,
            2,
            2,
            &Overrides::default(),
            Some(tmp.path())
        )
        .is_err()
    );
    assert_eq!(setting(&db, &name).unwrap(), future);
    assert_eq!(
        setting(&db, "decisions").unwrap().value.as_deref(),
        Some("existing")
    );
}
#[test]
fn append_preset_once() {
    let cfg = Config {
        enabled: true,
        terse: true,
        ..Config::default()
    };
    let first = execution::system1_context(&cfg, None, "task", "original");
    let again = execution::system1_context(&cfg, None, "steer", &first);
    assert_eq!(first, again);
    let root = std::path::Path::new(".");
    let launch = native_launch(Harness::Claude, root)
        .unwrap()
        .instructed(Harness::Claude, &first)
        .resuming(Harness::Claude, "session")
        .instructed(Harness::Claude, &again);
    assert_eq!(launch.arguments.join(" ").matches(preset(true)).count(), 1);
    let mut opening = Opening::in_directory(root);
    opening.instructions = Some(&first);
    opening.resume = Some("session");
    assert_eq!(
        opening.acp_params()["_meta"]["antigravity"]["systemPrompt"]["append"],
        format!("original\n{}", preset(true))
    );
    assert_eq!(
        execution::system1_context(&Config::default(), None, "task", "original"),
        "original"
    );
}

#[test]
fn project_edits_compare_the_inherited_revision() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("db")).unwrap();
    let computer = Scope::Computer {
        machine: "desk".into(),
    };
    let project = Scope::Project {
        machine: "desk".into(),
        project: "project/23".into(),
    };
    let defaults = Overrides {
        terse: Some(true),
        ..Overrides::default()
    };
    system1::edit(&mut db, &computer, 0, 0, &defaults, Some(tmp.path()))
        .unwrap()
        .unwrap();
    let disabled = Overrides {
        terse: Some(false),
        ..Overrides::default()
    };
    assert!(
        system1::edit(&mut db, &project, 0, 0, &disabled, Some(tmp.path()))
            .unwrap()
            .is_err()
    );
    let pending = system1::edit(&mut db, &project, 0, 1, &disabled, None)
        .unwrap()
        .unwrap();
    assert!(pending.effective.terse);
    assert_eq!(pending.overrides.terse, Some(false));
    let receipt = execution::pending_setting(&db, &system1::name(&project))
        .unwrap()
        .unwrap();
    execution::acknowledge_setting(&mut db, &receipt).unwrap();
    assert!(!system1::read(&db, &project).unwrap().effective.terse);
    let cleared = system1::edit(
        &mut db,
        &project,
        1,
        1,
        &Overrides::default(),
        Some(tmp.path()),
    )
    .unwrap()
    .unwrap();
    assert!(cleared.effective.terse);
}

#[test]
fn ignore_unknown_acknowledgment() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("db")).unwrap();
    let scope = Scope::Computer {
        machine: "desk".into(),
    };
    system1::edit(
        &mut db,
        &scope,
        0,
        0,
        &Overrides {
            terse: Some(true),
            ..Overrides::default()
        },
        None,
    )
    .unwrap()
    .unwrap();
    let mut receipt = execution::pending_setting(&db, &system1::name(&scope))
        .unwrap()
        .unwrap();
    receipt.value = r#"{"version":2}"#.into();
    execution::acknowledge_setting(&mut db, &receipt).unwrap();
    assert_eq!(system1::read(&db, &scope).unwrap().applied_revision, 0);
}

#[test]
fn keep_only_approved_skill_metadata() {
    use orbist_system1::{Bank, Skill};
    let tmp = tempfile::tempdir().unwrap();
    let scope = Scope::Computer {
        machine: "local".into(),
    };
    let mut bank = Bank {
        version: 1,
        skills: vec![Skill {
            id: "lint".into(),
            description: "Check formatting".into(),
            keywords: vec!["lint".into()],
            category: "rust".into(),
        }],
    };
    system1::index(tmp.path(), &scope, &bank).unwrap();
    assert_eq!(system1::bank(tmp.path(), &scope), Some(bank.clone()));
    bank.skills[0].description = "/private/skill".into();
    assert!(system1::index(tmp.path(), &scope, &bank).is_err());
    assert_ne!(system1::bank(tmp.path(), &scope), Some(bank));
}

#[test]
fn proxy_wrapping_and_argv_validation() {
    let actions = ToolServer {
        program: "/opt/orbist".into(),
        arguments: vec![
            "mcp".into(),
            "--state".into(),
            "/tmp/s".into(),
            "--agent".into(),
            "t1".into(),
        ],
    };
    let proxied = actions.proxied("/opt/orbist");
    assert_eq!(proxied.program, "/opt/orbist");
    assert_eq!(
        proxied.arguments,
        vec![
            "mcp-proxy",
            "--",
            "/opt/orbist",
            "mcp",
            "--state",
            "/tmp/s",
            "--agent",
            "t1",
        ]
    );
    assert_eq!(proxied.proxied("/opt/orbist"), proxied);
    let target = proxied.proxy_target().unwrap();
    assert_eq!(target, actions);
    assert!(actions.matches_argv(&target.argv()));
    let mut bad = target.argv();
    bad.push("--extra".into());
    assert!(!actions.matches_argv(&bad));

    let mut claude = native_launch(Harness::Claude, Path::new("/roots/c")).unwrap();
    claude.serve(Harness::Claude, &proxied);
    let mcp = claude
        .arguments
        .iter()
        .position(|a| a == "--mcp-config")
        .and_then(|i| claude.arguments.get(i + 1))
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .unwrap();
    assert_eq!(
        mcp["mcpServers"]["orbist"],
        json!({
            "command": "/opt/orbist",
            "args": ["mcp-proxy", "--", "/opt/orbist", "mcp", "--state", "/tmp/s", "--agent", "t1"]
        })
    );

    let mut codex = native_launch(Harness::Codex, Path::new("/roots/x")).unwrap();
    codex.serve(Harness::Codex, &proxied);
    assert!(codex.arguments.contains(
        &r#"mcp_servers.orbist.args=["mcp-proxy","--","/opt/orbist","mcp","--state","/tmp/s","--agent","t1"]"#.to_owned()
    ));

    let acp = proxied.acp();
    assert_eq!(acp["command"], "/opt/orbist");
    assert_eq!(
        acp["args"],
        json!([
            "mcp-proxy",
            "--",
            "/opt/orbist",
            "mcp",
            "--state",
            "/tmp/s",
            "--agent",
            "t1"
        ])
    );
}

#[test]
fn managed_hooks_avoid_duplicate_prompts() {
    let prompt_only = Config {
        enabled: true,
        skills: true,
        terse: true,
        ..Config::default()
    };
    assert_eq!(claude_hooks_config("orbist", &prompt_only, true), None);
    assert_eq!(codex_hooks_config("orbist", &prompt_only, true), None);

    let both = Config {
        enabled: true,
        skills: true,
        terse: true,
        compress: true,
        ..Config::default()
    };
    let managed_claude = claude_hooks_config("orbist", &both, true).unwrap();
    assert!(managed_claude["hooks"].get("UserPromptSubmit").is_none());
    assert_eq!(
        managed_claude["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
        "orbist hook claude PostToolUse"
    );

    let standalone_claude = claude_hooks_config("/opt/my orbist/bin", &both, false).unwrap();
    assert_eq!(
        standalone_claude["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"],
        "'/opt/my orbist/bin' hook claude UserPromptSubmit"
    );
    assert_eq!(
        standalone_claude["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
        "'/opt/my orbist/bin' hook claude PostToolUse"
    );

    let standalone_codex = codex_hooks_config("orbist", &both, false).unwrap();
    assert_eq!(
        standalone_codex["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"],
        "orbist hook codex UserPromptSubmit"
    );
    assert!(standalone_codex["hooks"].get("PostToolUse").is_none());

    let compress_only = Config {
        enabled: true,
        compress: true,
        ..Config::default()
    };
    assert_eq!(codex_hooks_config("orbist", &compress_only, false), None);
    assert_eq!(claude_hooks_config("", &both, false), None);

    let mut launch = native_launch(Harness::Claude, Path::new("/roots/c")).unwrap();
    launch.with_system1_hooks(Harness::Claude, "orbist", &both, true);
    launch.with_system1_hooks(Harness::Claude, "orbist", &both, true);
    assert_eq!(
        launch
            .arguments
            .iter()
            .filter(|a| a.as_str() == "--settings")
            .count(),
        1
    );

    launch.with_system1_session("");
    assert!(
        !launch
            .environment
            .iter()
            .any(|(k, _)| *k == SYSTEM1_SESSION_ENV)
    );
    launch.with_system1_session("sess-1");
    launch.with_system1_session("sess-2");
    let sessions: Vec<_> = launch
        .environment
        .iter()
        .filter(|(k, _)| *k == SYSTEM1_SESSION_ENV)
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(sessions, vec!["sess-2"]);
}

#[test]
fn opencode_bridge_maps_both_events_and_fails_open() {
    let source = opencode_bridge("/opt/orbist");
    assert!(source.contains("node:child_process"));
    assert!(source.contains("spawnSync"));
    assert!(source.contains(r#""hook", "opencode", "execute.after""#));
    assert!(source.contains(r#""execute.after""#));
    assert!(source.contains(r#""tool.execute.after""#));
    assert!(source.contains("ORBIST_SYSTEM1_SESSION"));
    assert!(source.contains("output.error != null"));
    assert!(source.contains("ctx.tool.hook"));
    assert!(source.contains("event.status === \"completed\""));
    assert!(!source.contains("//"));
    assert!(!source.contains("/*"));

    let tmp = tempfile::tempdir().unwrap();
    let written = write_opencode_bridge(tmp.path(), "/opt/orbist").unwrap();
    assert_eq!(written, tmp.path().join("orbist-system1.mjs"));
    assert_eq!(std::fs::read_to_string(&written).unwrap(), source);
    assert!(write_opencode_bridge(tmp.path(), "").is_err());
    assert!(write_opencode_bridge(tmp.path(), "orbist\nrm").is_err());
}

#[cfg(unix)]
fn fake_driver(bin: &Path, name: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(bin).unwrap();
    let script = bin.join(name);
    std::fs::write(&script, "#!/bin/sh\necho 2.1.121\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn ask_global(home: &mut orbist_fleet::Coordinator, text: &str) -> String {
    let cmd = Command::Ask {
        request: RequestId(text.into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed(text.into()),
    };
    let task = work::submit(home, "captain", &cmd).unwrap().unwrap().task.0;
    desktop::queue_run(home, &task).unwrap();
    task
}

#[cfg(unix)]
fn settle_ok(home: &mut orbist_fleet::Coordinator, setup: Setup<'_>, task: &str, session: &str) {
    desktop::settle_run(
        home,
        setup,
        task,
        Ok(execution::Turn {
            session: session.into(),
            reply: "ok".into(),
            tokens: 0,
        }),
    )
    .unwrap();
}

#[cfg(unix)]
fn enable_system1(home: &mut orbist_fleet::Coordinator, data: &Path) {
    token::provision(data).unwrap();
    let scope = Scope::Computer {
        machine: home.identity().device_name.clone(),
    };
    system1::edit(
        &mut Journal(home),
        &scope,
        0,
        0,
        &Overrides {
            enabled: Some(true),
            terse: Some(true),
            compress: Some(true),
            prune: Some(true),
            ..Overrides::default()
        },
        Some(data),
    )
    .unwrap()
    .unwrap();
}

#[cfg(unix)]
#[test]
fn managed_order_wires_claude_proxy_hooks_and_session() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    fake_driver(&bin, "claude");
    let programs = Programs::confined(&bin, tmp.path());
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let setup = Setup {
        data: &data,
        programs: &programs,
    };
    let mut home = support::home(&data);

    let t0 = ask_global(&mut home, "baseline");
    desktop::choose_login(&mut home, setup, "global", "Pinned:system-claude").unwrap();
    let mut base_orders = desktop::prepare_runs(&mut home, setup).unwrap();
    let actions = ToolServer {
        program: "/opt/orbist".into(),
        arguments: vec!["mcp".into(), "--agent".into(), t0.clone()],
    };
    base_orders[0].serve_actions(&actions);
    assert!(
        !base_orders[0]
            .launch()
            .arguments
            .iter()
            .any(|a| a == "--settings" || a.contains("mcp-proxy"))
    );
    assert!(
        !base_orders[0]
            .launch()
            .environment
            .iter()
            .any(|(k, _)| *k == SYSTEM1_SESSION_ENV)
    );
    settle_ok(&mut home, setup, &t0, "sess-0");

    enable_system1(&mut home, &data);
    let t1 = ask_global(&mut home, "optimize claude");
    execution::keep_session(
        &mut Journal(&mut home),
        &t1,
        &AgentSession {
            account: "system-claude".into(),
            mode: "Pinned:system-claude".into(),
            session: "sess-42".into(),
            confirmed: Some("sess-42".into()),
            ..AgentSession::default()
        },
    )
    .unwrap();
    let mut orders = desktop::prepare_runs(&mut home, setup).unwrap();
    let actions1 = ToolServer {
        program: "/opt/orbist".into(),
        arguments: vec![
            "mcp".into(),
            "--state".into(),
            "/data".into(),
            "--agent".into(),
            t1.clone(),
        ],
    };
    orders[0].serve_actions(&actions1);
    let env = &orders[0].launch().environment;
    assert!(env.contains(&("ORBIST_SYSTEM1_TASK", t1)));
    assert!(env.contains(&("ORBIST_DATA_DIR", "/data".into())));
    let args = &orders[0].launch().arguments;
    assert_eq!(args.join(" ").matches(preset(true)).count(), 1);
    let settings = args
        .iter()
        .position(|a| a == "--settings")
        .and_then(|i| args.get(i + 1))
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .unwrap();
    assert!(settings["hooks"].get("UserPromptSubmit").is_none());
    assert_eq!(
        settings["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
        "/opt/orbist hook claude PostToolUse"
    );
    let mcp = args
        .iter()
        .position(|a| a == "--mcp-config")
        .and_then(|i| args.get(i + 1))
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .unwrap();
    let proxied = ToolServer {
        program: mcp["mcpServers"]["orbist"]["command"]
            .as_str()
            .unwrap()
            .to_owned(),
        arguments: serde_json::from_value(mcp["mcpServers"]["orbist"]["args"].clone()).unwrap(),
    };
    assert!(actions1.matches_argv(&proxied.proxy_target().unwrap().argv()));
    assert!(
        orders[0]
            .launch()
            .environment
            .iter()
            .any(|(k, v)| *k == SYSTEM1_SESSION_ENV && v == "sess-42")
    );
}

#[cfg(unix)]
#[test]
fn managed_order_wires_codex_and_antigravity_proxy() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    fake_driver(&bin, "codex");
    fake_driver(&bin, "agy");
    let programs = Programs::confined(&bin, tmp.path());
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let setup = Setup {
        data: &data,
        programs: &programs,
    };
    let mut home = support::home(&data);
    enable_system1(&mut home, &data);

    desktop::choose_login(&mut home, setup, "global", "Pinned:system-codex").unwrap();
    let t2 = ask_global(&mut home, "optimize codex");
    let mut codex_orders = desktop::prepare_runs(&mut home, setup).unwrap();
    let actions2 = ToolServer {
        program: "/opt/orbist".into(),
        arguments: vec!["mcp".into(), "--agent".into(), t2.clone()],
    };
    codex_orders[0].serve_actions(&actions2);
    assert!(
        !codex_orders[0]
            .launch()
            .arguments
            .iter()
            .any(|a| a == "--settings")
    );
    assert!(codex_orders[0].launch().arguments.contains(&format!(
        r#"mcp_servers.orbist.args=["mcp-proxy","--","/opt/orbist","mcp","--agent","{t2}"]"#
    )));
    settle_ok(&mut home, setup, &t2, "sess-codex");

    execution::record_login(&mut Journal(&mut home), "agy-team", "antigravity").unwrap();
    desktop::choose_login(&mut home, setup, "global", "Pinned:agy-team").unwrap();
    let t3 = ask_global(&mut home, "optimize agy");
    let mut agy_orders = desktop::prepare_runs(&mut home, setup).unwrap();
    let actions3 = ToolServer {
        program: "/opt/orbist".into(),
        arguments: vec!["mcp".into(), "--agent".into(), t3.clone()],
    };
    agy_orders[0].serve_actions(&actions3);
    assert_eq!(agy_orders[0].servers().len(), 1);
    assert_eq!(agy_orders[0].servers()[0]["command"], "/opt/orbist");
    assert_eq!(
        agy_orders[0].servers()[0]["args"],
        json!(["mcp-proxy", "--", "/opt/orbist", "mcp", "--agent", t3])
    );
}

#[cfg(unix)]
#[test]
fn applied_device_policy_keeps_orbist_approval_tools() {
    use orbist_protocol::control::{SettingKey, SettingValue};
    orbist_trace::skip!("Inspect the production launch after two device edits");
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    fake_driver(&bin, "claude");
    let programs = Programs::confined(&bin, tmp.path());
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let setup = Setup {
        data: &data,
        programs: &programs,
    };
    let mut home = support::home(&data);
    let node = home.identity().node_key.clone();
    for (base, key, value) in [
        (0, SettingKey::Permission, SettingValue::Ask),
        (1, SettingKey::Mcp, SettingValue::Disabled),
    ] {
        let config = home.edit_device(&node, key, value, base).unwrap();
        desktop::install_revision(&data, config.desired, &config.values).unwrap();
        home.settle_local_settings(config.desired, None).unwrap();
    }
    let task = ask_global(&mut home, "restricted");
    desktop::choose_login(&mut home, setup, "global", "Pinned:system-claude").unwrap();
    let mut orders = desktop::prepare_runs(&mut home, setup).unwrap();
    orders[0].serve_actions(&ToolServer {
        program: "/opt/orbist".into(),
        arguments: vec!["mcp".into(), "--agent".into(), task],
    });
    let args = &orders[0].launch().arguments;
    assert!(!args.iter().any(|arg| arg == "bypassPermissions"));
    assert!(args.iter().any(|arg| arg == "--strict-mcp-config"));
    assert!(
        args.iter()
            .any(|arg| arg == "mcp__orbist__approval_request")
    );
}
