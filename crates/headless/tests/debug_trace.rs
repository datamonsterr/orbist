#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use orbist_domain::projects::NavigationTarget;
use orbist_protocol::{Capture, Command, CrewStatus, LocalReply, LocalRequest, RequestId};
use serde_json::Value;
use std::{fs, process};
use support::{Client, agent, start_coordinator};

const AGENT: &str = r#"
read line
echo '{"type":"system","subtype":"init","session_id":"test-session","model":"test-model"}'
echo '{"type":"control_request","request_id":"check","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo tool-canary"}}}'
read reply
echo '{"type":"result","session_id":"test-session","result":"finished the check","usage":{"input_tokens":3,"output_tokens":4}}'
"#;

fn ask(client: &mut Client, request: &str, text: &str) -> String {
    let reply = client.call(&LocalRequest::Submit(Command::Ask {
        request: RequestId(request.into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed(text.into()),
    }));
    let LocalReply::Accepted { task } = reply else {
        panic!("{reply:?}");
    };
    task
}

fn read_trace(traces: &std::path::Path) -> Vec<Value> {
    let files = fs::read_dir(traces)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(files.len(), 1);
    let path = files[0].path();
    let id = path.file_stem().unwrap().to_str().unwrap();
    let log = fs::read_to_string(&path).unwrap();
    assert!(!log.contains("canary"));
    let events: Vec<Value> = log
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()
        .unwrap();
    for (i, row) in events.iter().enumerate() {
        assert_eq!(row["trace_id"], id);
        assert_eq!(row["seq"], i + 1);
    }
    events
}

#[test]
fn live_trace_links_requests_approvals_sessions_and_interruptions() {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path();
    let state = dir.join("home");
    let traces = dir.join("traces");
    let bin = agent(dir, AGENT);
    let mut command = process::Command::new(env!("CARGO_BIN_EXE_orbist-headless"));
    command
        .arg("--debug")
        .env("ORBIST_TRACE_DIR", &traces)
        .env("PRIVATE_TEST_TOKEN", "env-canary");
    let (service, _) = start_coordinator(&mut command, &state, &bin, &[]);
    let mut client = Client::connect(&state);
    let task = ask(&mut client, "run", "check this change");
    let view = client.until(|view| !view.approvals.is_empty());
    let approval = view.approvals[0].id.clone();
    assert_eq!(
        client.call(&LocalRequest::Approve {
            lifetime: orbist_protocol::local::ApprovalLifetime::Once,
            approval,
            allow: true
        }),
        LocalReply::Done
    );
    client.until(|view| {
        view.runs
            .iter()
            .any(|run| run.task == task && run.status == CrewStatus::Landed)
    });
    let stopped = ask(&mut client, "stop", "password=chat-canary");
    client.until(|view| view.approvals.iter().any(|a| a.task == stopped));
    assert_eq!(
        client.call(&LocalRequest::Stop {
            task: stopped.clone()
        }),
        LocalReply::Done
    );
    client.until(|view| {
        view.runs
            .iter()
            .any(|run| run.task == stopped && run.status == CrewStatus::Failed)
    });

    drop(client);
    drop(service);
    let events = read_trace(&traces);
    let chat = |event: &str, text: &str| {
        events
            .iter()
            .position(|row| {
                row["event"] == event
                    && row["fields"]["task"] == task
                    && row["fields"]["text"] == text
            })
            .unwrap()
    };
    assert!(chat("chat.user", "check this change") < chat("chat.assistant", "finished the check"));
    assert!(events.iter().any(|row| row["event"] == "driver.model"
        && row["fields"]["session"] == "test-session"
        && row["fields"]["model"] == "test-model"));
    for (name, expected) in [
        ("approval.requested", &task),
        ("approval.decided", &task),
        ("run.done", &task),
        ("run.stop_requested", &stopped),
        ("approval.interrupted", &stopped),
        ("run.failed", &stopped),
    ] {
        assert!(
            events
                .iter()
                .any(|row| row["event"] == name && row["fields"]["task"] == *expected),
            "missing {name}"
        );
    }
    let stop = events
        .iter()
        .find(|row| {
            row["event"] == "service.request"
                && row["fields"]["operation"] == "stop"
                && row["fields"]["task"] == stopped
        })
        .unwrap();
    assert!(events.iter().any(|row| row["event"] == "service.reply"
        && row["fields"]["request_id"] == stop["fields"]["request_id"]
        && row["fields"]["outcome"] == "ok"));
    assert!(
        events
            .iter()
            .any(|row| row["fields"]["task"] == stopped && row["fields"]["text"] == "[redacted]")
    );
}

fn keychain_shared() -> bool {
    cfg!(target_os = "linux") || std::env::var("ORBIST_KEYRING").as_deref() == Ok("1")
}

#[test]
fn vault_canary_is_absent_from_timeline_cards_and_debug_trace() {
    use orbist_engine::execution::{DeviceVault, Vault};
    if !keychain_shared() {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path();
    let state = dir.join("home");
    let vault = DeviceVault::new(&state);
    let canary = "orchid-canary-42013";
    vault.store("host-canary", &canary.into()).unwrap();
    let traces = dir.join("traces");
    let bin = agent(
        dir,
        &AGENT
            .replace("tool-canary", canary)
            .replace("finished the check", &format!("finished {canary}")),
    );
    let mut command = process::Command::new(env!("CARGO_BIN_EXE_orbist-headless"));
    command.arg("--debug").env("ORBIST_TRACE_DIR", &traces);
    let (service, _) = start_coordinator(&mut command, &state, &bin, &[]);
    let mut client = Client::connect(&state);
    let task = ask(&mut client, "run", "check this change");
    let view = client.until(|view| !view.approvals.is_empty());
    assert!(view.cards.iter().any(|c| c.lead.contains("[masked]")));
    assert!(!serde_json::to_string(&view).unwrap().contains(canary));
    assert_eq!(
        client.call(&LocalRequest::Approve {
            approval: view.approvals[0].id.clone(),
            allow: true,
            lifetime: orbist_protocol::local::ApprovalLifetime::Once
        }),
        LocalReply::Done
    );
    let view = client.until(|view| {
        view.runs
            .iter()
            .any(|run| run.task == task && run.status == CrewStatus::Landed)
    });
    assert!(!serde_json::to_string(&view).unwrap().contains(canary));
    assert!(
        view.turns
            .iter()
            .any(|turn| turn.message.contains("finished [masked]"))
    );
    drop(client);
    drop(service);
    assert_ne!(read_trace(&traces), [] as [Value; 0]);
    vault.remove("host-canary").unwrap();
}
