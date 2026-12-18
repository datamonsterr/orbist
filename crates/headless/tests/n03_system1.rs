#![allow(clippy::unwrap_used)]
use orbist_fleet::Coordinator;
use orbist_headless::system1::settings;
use orbist_protocol::{LocalReply, LocalRequest, NodeKey, PeerIdentity, TailnetId};
use orbist_system1::{Overrides, Scope, Target};
#[test]
fn reject_stale_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let mut home = Coordinator::restore(
        PeerIdentity {
            node_key: NodeKey("home-key".into()),
            device_name: "desk".into(),
            tailnet_id: TailnetId("local".into()),
        },
        "127.0.0.1:1".parse().unwrap(),
        orbist_store::Store::open(&tmp.path().join("db")).unwrap(),
    )
    .unwrap();
    let scope = Scope::Computer {
        machine: "desk".into(),
    };
    let edit = |revision, chain| LocalRequest::EditSystem1 {
        scope: scope.clone(),
        revision,
        computer_revision: revision,
        overrides: Overrides {
            terse: Some(true),
            chain,
            ..Overrides::default()
        },
    };
    let first = settings(&mut home, tmp.path(), &edit(0, None));
    assert!(
        matches!(&first,LocalReply::System1(s) if s.revision==1 && s.applied_revision==1 && s.effective.terse)
    );
    assert!(
        matches!(settings(&mut home, tmp.path(), &edit(0,None)),LocalReply::System1Conflict(s) if s.revision==1)
    );
    for chain in [
        vec![Target::CheapestSlotted, Target::CheapestSlotted],
        vec![Target::CheapestSlotted, Target::CloudflareClef],
    ] {
        assert!(matches!(
            settings(&mut home, tmp.path(), &edit(1, Some(chain))),
            LocalReply::Refused { .. }
        ));
    }
    assert_eq!(
        settings(&mut home, tmp.path(), &LocalRequest::ReadSystem1 { scope }),
        first
    );
}

#[cfg(unix)]
#[allow(clippy::panic)]
mod support;
#[cfg(unix)]
#[path = "../../engine/tests/system1/token.rs"]
mod token;

#[cfg(unix)]
fn keychain_shared() -> bool {
    cfg!(target_os = "linux") || std::env::var("ORBIST_KEYRING").as_deref() == Ok("1")
}

#[cfg(unix)]
#[test]
fn compare_revisions_across_local_connections() {
    use support::{Client, coordinator};
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("home");
    let (_home, _) = coordinator(&state, dir.path(), &[]);
    let mut left = Client::connect(&state);
    let mut right = Client::connect(&state);
    let scope = Scope::Computer {
        machine: "desk".into(),
    };
    let edit = LocalRequest::EditSystem1 {
        scope: scope.clone(),
        revision: 0,
        computer_revision: 0,
        overrides: Overrides {
            compress: Some(true),
            ..Overrides::default()
        },
    };
    let current = left.call(&edit);
    assert!(matches!(&current, LocalReply::System1(s) if s.effective.compress));
    assert!(matches!(right.call(&edit),LocalReply::System1Conflict(s) if s.revision == 1));
    assert_eq!(right.call(&LocalRequest::ReadSystem1 { scope }), current);
    assert!(matches!(
        right.call(&LocalRequest::ReadSystem1 {
            scope: Scope::Computer {
                machine: "stranger".into()
            }
        }),
        LocalReply::Refused { .. }
    ));
}

#[cfg(unix)]
use serde_json::{Value, json};
#[cfg(unix)]
use std::{
    io::{Read, Write},
    os::unix::net::UnixListener,
    path::Path,
    process::{Command, Stdio},
    thread,
};

#[cfg(unix)]
fn invoke(state: &Path, cwd: &Path, harness: &str, event: &str, input: &[u8]) -> Vec<u8> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
        .args(["hook", harness, event])
        .env("ORBIST_DATA_DIR", state)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdin.take().unwrap().write_all(input));
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    out.stdout
}

#[cfg(unix)]
#[test]
fn fail_open_without_service() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input=json!({"session_id":"session","cwd":dir,"prompt":"private","result":"private","call_id":"call"}).to_string();
    for (h, e) in [
        ("claude", "UserPromptSubmit"),
        ("codex", "UserPromptSubmit"),
        ("opencode", "execute.after"),
    ] {
        assert_eq!(invoke(dir, dir, h, e, input.as_bytes()), b"");
    }
    let stalled = UnixListener::bind(dir.join("local.sock")).unwrap();
    let held = thread::scope(|s| {
        let service = s.spawn(|| {
            let (mut stream, _) = stalled.accept().unwrap();
            let mut size = [0; 4];
            stream.read_exact(&mut size).unwrap();
            let mut frame = vec![0; u32::from_be_bytes(size) as usize];
            stream.read_exact(&mut frame).unwrap();
            assert!(matches!(
                serde_json::from_slice::<orbist_protocol::LocalRequest>(&frame).unwrap(),
                orbist_protocol::LocalRequest::System1Hook { .. }
            ));
            stream
        });
        let out = invoke(dir, dir, "codex", "UserPromptSubmit", input.as_bytes());
        assert_eq!(out, b"");
        service.join().unwrap()
    });
    let mut held = held;
    let mut rest = Vec::new();
    held.read_to_end(&mut rest).unwrap();
    assert!(
        rest.is_empty(),
        "the service never replied, so the hook must have abandoned the connection itself"
    );
}

#[cfg(unix)]
#[test]
fn adapt_hook_frames() {
    use orbist_system1::HookResult;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let listener = UnixListener::bind(dir.join("local.sock")).unwrap();
    for (h, e, result, expected) in [
        (
            "claude",
            "UserPromptSubmit",
            HookResult::Append("context".into()),
            json!({"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":"context"}}),
        ),
        (
            "codex",
            "UserPromptSubmit",
            HookResult::Append("context".into()),
            json!({"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":"context"}}),
        ),
        (
            "claude",
            "PostToolUse",
            HookResult::Replace(json!("small")),
            json!({"hookSpecificOutput":{"hookEventName":"PostToolUse","updatedToolOutput":"small"}}),
        ),
        (
            "opencode",
            "execute.after",
            HookResult::Replace(json!("small")),
            json!({"result":"small"}),
        ),
    ] {
        let input = json!({"session_id":"session","cwd":dir,"hook_event_name":e,"turn_id":"turn","prompt":"p","tool_use_id":"tool","tool_response":"text","call_id":"call","result":"text"});
        thread::scope(|s| {
            let child = s.spawn(|| invoke(dir, dir, h, e, input.to_string().as_bytes()));
            let (mut stream, _) = listener.accept().unwrap();
            let mut size = [0; 4];
            stream.read_exact(&mut size).unwrap();
            let mut frame = vec![0; u32::from_be_bytes(size) as usize];
            stream.read_exact(&mut frame).unwrap();
            let request: LocalRequest = serde_json::from_slice(&frame).unwrap();
            assert!(
                matches!(request,LocalRequest::System1Hook{event} if event.harness==h && event.event==e && event.session=="session" && (h!="codex"||event.operation=="turn"))
            );
            let reply = serde_json::to_vec(&LocalReply::System1Hook(result)).unwrap();
            stream
                .write_all(&u32::try_from(reply.len()).unwrap().to_be_bytes())
                .unwrap();
            stream.write_all(&reply).unwrap();
            drop(stream);
            let (mut ack, _) = listener.accept().unwrap();
            let mut header = [0; 4];
            ack.read_exact(&mut header).unwrap();
            drop(ack);
            assert_eq!(
                serde_json::from_slice::<Value>(&child.join().unwrap()).unwrap(),
                expected
            );
        });
    }
    for (h, e, input) in [
        ("claude","PostToolUse",json!({"session_id":"s","tool_use_id":"id","cwd":dir,"claude_code_version":"2.1.120","tool_response":"output"}).to_string().into_bytes()),
        ("claude", "UserPromptSubmit", b"{".to_vec()),
        ("claude", "UserPromptSubmit", b"{} {}".to_vec()),
        ("claude", "UserPromptSubmit", vec![b'x'; (1 << 20) + 1]),
        (
            "codex",
            "PostToolUse",
            json!({"session_id":"s","tool_use_id":"t","cwd":dir,"tool_response":"text"})
                .to_string()
                .into_bytes(),
        ),
        (
            "opencode",
            "execute.after",
            json!({"session_id":"s","call_id":"t","cwd":dir,"result":"text","status":"error"})
                .to_string()
                .into_bytes(),
        ),
        (
            "codex",
            "UserPromptSubmit",
            json!({"session_id":"s","cwd":dir,"prompt":"p","hook_event_name":"Stop"})
                .to_string()
                .into_bytes(),
        ),
    ] {
        assert_eq!(invoke(dir, dir, h, e, &input), b"");
    }
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err());
}

#[cfg(unix)]
#[test]
fn isolate_concurrent_hooks() {
    use support::{Client, coordinator};
    if !keychain_shared() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("home");
    let (_home, _) = coordinator(&state, dir.path(), &[]);
    token::provision(&state).unwrap();
    let mut client = Client::connect(&state);
    let dirs = [dir.path().join("left"), dir.path().join("right")];
    for (i, path) in dirs.iter().enumerate() {
        std::fs::create_dir(path).unwrap();
        assert_eq!(
            client.call(&LocalRequest::AddProject {
                folder: path.display().to_string(),
                goal: "test".into()
            }),
            LocalReply::Done
        );
        assert!(matches!(
            client.call(&LocalRequest::EditSystem1 {
                scope: Scope::Project {
                    machine: "desk".into(),
                    project: (i + 1).to_string()
                },
                revision: 0,
                computer_revision: 0,
                overrides: Overrides {
                    enabled: Some(true),
                    standalone: Some(true),
                    terse: Some(i == 0),
                    ..Overrides::default()
                }
            }),
            LocalReply::System1(_)
        ));
    }
    let run = |i: usize| {
        let input = json!({"session_id":format!("session-{i}"),"turn_id":"same","cwd":dirs[i],"prompt":"test"});
        invoke(
            &state,
            &dirs[i],
            "codex",
            "UserPromptSubmit",
            input.to_string().as_bytes(),
        )
    };
    thread::scope(|s| {
        let a = s.spawn(|| run(0));
        let b = s.spawn(|| run(1));
        assert!(
            String::from_utf8(a.join().unwrap())
                .unwrap()
                .contains("additionalContext")
        );
        assert_eq!(b.join().unwrap(), b"");
    });
    assert!(
        String::from_utf8(run(0))
            .unwrap()
            .contains("additionalContext")
    );
    token::credential(&state, None).unwrap();
    assert_eq!(run(0), b"");
    let rows = client.call(&LocalRequest::Records {
        scope: "engine".into(),
    });
    assert_eq!(
        serde_json::to_string(&rows)
            .unwrap()
            .matches("utf8-v1")
            .count(),
        1
    );
}

#[cfg(unix)]
#[test]
fn proxy_uses_project_settings_and_records_flushed_page() {
    use std::os::unix::fs::PermissionsExt;
    use support::{Client, coordinator};
    if !keychain_shared() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("home");
    let (_home, _) = coordinator(&state, root.path(), &[]);
    token::provision(&state).unwrap();
    let mut api = Client::connect(&state);
    assert_eq!(
        api.call(&LocalRequest::AddProject {
            folder: root.path().display().to_string(),
            goal: "tools".into()
        }),
        LocalReply::Done
    );
    let mut limits = orbist_system1::Config::default().limits;
    limits.schema_bytes = 1;
    assert!(matches!(
        api.call(&LocalRequest::EditSystem1 {
            scope: Scope::Project {
                machine: "desk".into(),
                project: "1".into()
            },
            revision: 0,
            computer_revision: 0,
            overrides: Overrides {
                enabled: Some(true),
                standalone: Some(true),
                prune: Some(true),
                limits: Some(limits),
                ..Overrides::default()
            }
        }),
        LocalReply::System1(_)
    ));
    let server = root.path().join("tools");
    let page = json!({"jsonrpc":"2.0","id":"page","result":{"nextCursor":"next","tools":[{"name":"hide","inputSchema":{"type":"object"}},{"name":"approval_request","inputSchema":{"type":"object"}}]}});
    std::fs::write(
        &server,
        format!("#!/bin/sh\nread -r request || exit 1\nprintf '%s\\n' '{page}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_orbist-headless"));
    command
        .current_dir(root.path())
        .env("ORBIST_DATA_DIR", &state)
        .args(["mcp-proxy", "--"])
        .arg(&server)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    assert!(!command.status().unwrap().success());
    let approval = api.view_after(&LocalRequest::View).approvals[0].id.clone();
    assert_eq!(
        api.call(&LocalRequest::Approve {
            lifetime: orbist_protocol::local::ApprovalLifetime::Once,
            approval,
            allow: true
        }),
        LocalReply::Done
    );
    token::credential(&state, None).unwrap();
    assert!(!command.status().unwrap().success());
    token::provision(&state).unwrap();
    let mut child = command.spawn().unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":"page","method":"tools/list"})
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let mut expected = page;
    expected["result"]["tools"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        expected
    );
    let rows = api.call(&LocalRequest::Records {
        scope: "engine".into(),
    });
    assert_eq!(
        serde_json::to_string(&rows)
            .unwrap()
            .matches("utf8-v1")
            .count(),
        1
    );
}

#[cfg(unix)]
#[test]
fn opt_in_requires_a_device_token_and_survives_restart() {
    use support::{Client, coordinator};
    if !keychain_shared() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("home");
    let (service, _) = coordinator(&state, dir.path(), &[]);
    let mut client = Client::connect(&state);
    let scope = Scope::Computer {
        machine: "desk".into(),
    };
    let edit = |revision, enabled| LocalRequest::EditSystem1 {
        scope: scope.clone(),
        revision,
        computer_revision: revision,
        overrides: Overrides {
            enabled: Some(enabled),
            standalone: Some(true),
            terse: Some(true),
            ..Overrides::default()
        },
    };
    let read = LocalRequest::ReadSystem1 {
        scope: scope.clone(),
    };
    let initial = client.call(&read);
    assert!(matches!(&initial, LocalReply::System1(s) if !s.effective.enabled));
    assert!(
        matches!(client.call(&edit(0,true)), LocalReply::Refused { reason } if reason.contains("API token"))
    );
    token::provision(&state).unwrap();

    for invalid in [
        "",
        "  ",
        "abc\r\nextra",
        "ya29.fixture",
        "eyJfixture.fake.token",
    ] {
        if invalid.trim().is_empty() {
            assert!(token::credential(&state, Some(invalid)).is_err());
            token::credential(&state, None).unwrap();
        } else {
            token::credential(&state, Some(invalid)).unwrap();
        }
        assert!(matches!(
            client.call(&edit(0, true)),
            LocalReply::Refused { .. }
        ));
        assert_eq!(client.call(&read), initial);
    }
    token::provision(&state).unwrap();
    let saved = client.call(&edit(0, true));
    assert!(matches!(&saved, LocalReply::System1(s) if s.effective.enabled));
    assert!(
        !serde_json::to_string(&saved)
            .unwrap()
            .contains("fixture-token")
    );
    drop(client);
    drop(service);
    let (_service, _) = coordinator(&state, dir.path(), &[]);
    let mut client = Client::connect(&state);
    assert_eq!(client.call(&read), saved);
    token::credential(&state, None).unwrap();
    assert!(matches!(
        client.call(&edit(1, true)),
        LocalReply::Refused { .. }
    ));
    assert!(
        matches!(client.call(&edit(1,false)), LocalReply::System1(s) if !s.effective.enabled && s.effective.terse)
    );
}

#[cfg(unix)]
#[test]
fn token_management_reads_stdin_without_echo_or_automatic_activation() {
    use orbist_engine::execution::{DeviceVault, Vault};
    use std::{io::Write as _, process::Stdio};
    if !keychain_shared() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    token::provision(state).unwrap();
    let run = |name: &str, value: Option<&str>| {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_orbist-headless"));
        cmd.arg("system1-token")
            .arg("--state")
            .arg(state)
            .arg(name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if value.is_none() {
            cmd.arg("--remove");
        }
        let mut child = cmd.spawn().unwrap();
        if let Some(value) = value {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(value.as_bytes())
                .unwrap();
        }
        let result = child.wait_with_output().unwrap();
        for stream in [&result.stdout, &result.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains("private-test-value"));
        }
        result.status.success()
    };
    assert!(!run("other", Some("private-test-value")));
    assert!(!run("test-provider", Some("private-test-value\nextra")));
    assert!(run("test-provider", Some("private-test-value\r\n")));
    assert!(DeviceVault::new(state).contains("test-provider").unwrap());
    assert!(run("test-provider", None));
    assert!(!DeviceVault::new(state).contains("test-provider").unwrap());
}
