#![allow(clippy::unwrap_used)]
use orbist_engine::execution::spill::{Owner, Spills, compact, frame};
use orbist_system1::{Output, SpillError, SpillStore};
#[test]
fn confine_spill_reads() {
    let dir = tempfile::tempdir().unwrap();
    let owner = Owner {
        user: "owner".into(),
        machine: "desk".into(),
        project: "1".into(),
        session: "s".into(),
        operation: "op".into(),
        revision: 1,
    };
    let open = |owner, now| Spills::new(dir.path(), [7; 32], owner, now, 10, 100_000);
    let mut local = open(owner.clone(), 1);
    let output = Output {
        stdout: b"abc\n".repeat(400),
        stderr: b"late failure".to_vec(),
        exit: Some(2),
    };
    let (_, h) = compact(&mut local, &output, 40, None);
    let h = h.unwrap();
    for foreign in [
        Owner {
            project: "2".into(),
            ..owner.clone()
        },
        Owner {
            machine: "other".into(),
            ..owner.clone()
        },
        Owner {
            session: "other".into(),
            ..owner.clone()
        },
        Owner {
            revision: 2,
            ..owner.clone()
        },
    ] {
        assert_eq!(
            open(foreign, 2).read(&h, 0, 50),
            Err(SpillError::Unavailable)
        );
    }
    let restarted = open(owner.clone(), 3);
    assert_eq!(restarted.read(&h, u64::MAX, 1), Err(SpillError::Range));
    assert_eq!(restarted.read(&h, 0, u32::MAX), Err(SpillError::Range));
    let mut raw = vec![];
    loop {
        let page = restarted.read(&h, raw.len() as u64, 73).unwrap();
        raw.extend(page.bytes);
        if page.next.is_none() {
            break;
        }
    }
    assert_eq!(raw, frame(&output));
    assert_eq!(open(owner, 11).read(&h, 0, 1), Err(SpillError::Unavailable));
    assert_eq!(local.read(&h, 0, 1), Err(SpillError::Unavailable));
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
fn reject_forged_hook_scope() {
    use orbist_protocol::{LocalReply, LocalRequest};
    use orbist_system1::HookEvent;
    use serde_json::json;
    if !keychain_shared() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let state = dir.path().join("home");
    let (_home, _) = support::coordinator(&state, dir.path(), &[]);
    token::provision(&state).unwrap();
    let mut api = support::Client::connect(&state);
    assert_eq!(
        api.call(&LocalRequest::AddProject {
            folder: root.display().to_string(),
            goal: "hook".into()
        }),
        LocalReply::Done
    );
    assert!(matches!(
        api.call(&LocalRequest::EditSystem1 {
            scope: orbist_system1::Scope::Computer {
                machine: "desk".into()
            },
            revision: 0,
            computer_revision: 0,
            overrides: orbist_system1::Overrides {
                enabled: Some(true),
                standalone: Some(true),
                terse: Some(true),
                ..orbist_system1::Overrides::default()
            }
        }),
        LocalReply::System1(_)
    ));
    for payload in [
        json!({"machine":"other"}),
        json!({"project":"123"}),
        json!({"managed":true}),
        json!({"task":"foreign"}),
        json!({"managed_task":"forged"}),
    ] {
        let mut payload = payload;
        payload["prompt"] = json!("private");
        let event = HookEvent {
            harness: "claude".into(),
            event: "UserPromptSubmit".into(),
            session: "session".into(),
            operation: "op".into(),
            cwd: root.display().to_string(),
            payload,
        };
        assert!(matches!(
            api.call(&LocalRequest::System1Hook { event }),
            LocalReply::Refused { .. }
        ));
    }
    let other = root.join("other");
    std::fs::create_dir(&other).unwrap();
    assert_eq!(
        api.call(&LocalRequest::AddProject {
            folder: other.display().to_string(),
            goal: "second".into()
        }),
        LocalReply::Done
    );
    let mut event = HookEvent {
        harness: "claude".into(),
        event: "UserPromptSubmit".into(),
        session: "session".into(),
        operation: "op".into(),
        cwd: root.display().to_string(),
        payload: json!({"prompt":"test"}),
    };
    assert!(matches!(
        api.call(&LocalRequest::System1Hook {
            event: event.clone()
        }),
        LocalReply::System1Hook(orbist_system1::HookResult::Append(_))
    ));
    event.cwd = other.display().to_string();
    assert!(matches!(
        api.call(&LocalRequest::System1Hook { event }),
        LocalReply::Refused { .. }
    ));
    assert!(!state.join("system1-spills").exists());
}

#[cfg(unix)]
#[test]
fn fence_proxy_launch() {
    use orbist_protocol::{LocalReply, LocalRequest};
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    if !keychain_shared() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("home");
    let (_home, _) = support::coordinator(&state, dir.path(), &[]);
    token::provision(&state).unwrap();
    let mut api = support::Client::connect(&state);
    assert_eq!(
        api.call(&LocalRequest::AddProject {
            folder: dir.path().display().to_string(),
            goal: "proxy".into()
        }),
        LocalReply::Done
    );
    assert!(matches!(
        api.call(&LocalRequest::EditSystem1 {
            scope: orbist_system1::Scope::Computer {
                machine: "desk".into()
            },
            revision: 0,
            computer_revision: 0,
            overrides: orbist_system1::Overrides {
                enabled: Some(true),
                standalone: Some(true),
                ..orbist_system1::Overrides::default()
            }
        }),
        LocalReply::System1(_)
    ));
    let server = dir.path().join("server");
    let write_server = |version: &str| {
        std::fs::write(
            &server,
            format!("#!/bin/sh\nprintf '%s' '{version}' > \"$1\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o700)).unwrap();
    };
    write_server("v1");
    let run = |argument: &str| {
        Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
            .current_dir(dir.path())
            .env("ORBIST_DATA_DIR", &state)
            .args(["mcp-proxy", "--"])
            .arg(&server)
            .arg(argument)
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(!run("approved"));
    let approval = api.view_after(&LocalRequest::View).approvals[0].id.clone();
    write_server("changed");
    for request in [
        LocalRequest::Approve {
            approval: approval.clone(),
            allow: true,
            lifetime: orbist_protocol::local::ApprovalLifetime::AlwaysV1,
        },
        LocalRequest::ApproveAlways {
            approval: approval.clone(),
        },
    ] {
        assert!(matches!(api.call(&request), LocalReply::Refused { .. }));
    }
    let view = api.view_after(&LocalRequest::View);
    assert!(
        view.cards
            .iter()
            .any(|c| c.id == approval && c.lead.contains("revision changed"))
    );
    write_server("v1");
    assert_eq!(
        api.call(&LocalRequest::Approve {
            lifetime: orbist_protocol::local::ApprovalLifetime::Once,
            approval,
            allow: true
        }),
        LocalReply::Done
    );
    assert!(!run("swapped"));
    assert!(!dir.path().join("swapped").exists());
    write_server("v2");
    assert!(!run("approved"));
    assert!(!dir.path().join("approved").exists());
    write_server("v1");
    assert!(run("approved"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("approved")).unwrap(),
        "v1"
    );
    assert!(!run("approved"));
}
