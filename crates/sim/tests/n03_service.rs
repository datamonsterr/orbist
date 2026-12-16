#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]
#[path = "../../engine/tests/support/tls.rs"]
#[allow(dead_code)]
mod tls;

use orbist_engine::{
    desktop::Journal,
    execution::{self, DeviceVault, Programs, System1Receipt, Vault, system1, system1_receipts},
    work,
};
use orbist_headless::testing::Embedded;
use orbist_protocol::{LocalReply, LocalRequest};
use orbist_system1::{Config, HookEvent, HookResult, Output, Overrides, Scope, compress};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::Path,
};

fn call(state: &Path, request: &LocalRequest) -> LocalReply {
    let mut stream = UnixStream::connect(state.join("local.sock")).unwrap();
    let frame = serde_json::to_vec(request).unwrap();
    stream
        .write_all(&u32::try_from(frame.len()).unwrap().to_be_bytes())
        .unwrap();
    stream.write_all(&frame).unwrap();
    let mut size = [0; 4];
    stream.read_exact(&mut size).unwrap();
    let mut reply = vec![0; u32::from_be_bytes(size) as usize];
    stream.read_exact(&mut reply).unwrap();
    serde_json::from_slice(&reply).unwrap()
}

fn noisy() -> Value {
    let mut lines: Vec<String> = (0..400).map(|i| format!("work {i}")).collect();
    lines[150] = "ok: checkpoint".into();
    lines[250] = "error: boom at a.rs:1".into();
    json!({
        "stdout": lines.join("\n"),
        "stderr": "",
        "isImage": false,
        "interrupted": false
    })
}

fn hook(state: &Path, cwd: &Path, operation: &str) -> HookResult {
    let event = HookEvent {
        harness: "claude".into(),
        event: "PostToolUse".into(),
        session: "session-1".into(),
        operation: operation.into(),
        cwd: cwd.to_str().unwrap().into(),
        payload: json!({"tool_response": noisy()}),
    };
    match call(state, &LocalRequest::System1Hook { event }) {
        LocalReply::System1Hook(result) => result,
        other => panic!("{other:?}"),
    }
}

fn replaced(result: &HookResult) -> String {
    let HookResult::Replace(value) = result else {
        panic!("{result:?}");
    };
    value["stdout"].as_str().unwrap().to_owned()
}

#[test]
#[allow(clippy::too_many_lines)]
fn the_stock_service_asks_the_configured_provider_and_fails_soft() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let cwd = project.path().canonicalize().unwrap();
    let answer = json!({
        "id": "gen-7",
        "choices": [{"message": {"role": "assistant", "content": "{\"spans\":[{\"start\":150,\"end\":151}]}"}}],
        "usage": {"prompt_tokens": 50, "completion_tokens": 5, "cost": 0.00001}
    })
    .to_string();
    let server = tls::Server::start(vec![(200, vec![], answer)]);
    std::fs::write(state.path().join("system1-providers-ca.pem"), &server.ca).unwrap();
    std::fs::write(
        state.path().join("system1-providers.json"),
        json!({"version": 1, "bindings": [{
            "target": "cheapest_slotted",
            "destination": server.url("/v1/chat/completions"),
            "model": "tiny",
            "key": "n03-service-key",
            "revision": 1,
            "slot": "slot-a",
            "estimated_micros": 5,
            "price_per_million": 150_000
        }]})
        .to_string(),
    )
    .unwrap();
    DeviceVault::new(state.path())
        .store("n03-service-key", &SecretString::from("sk-live-canary"))
        .unwrap();
    let service = Embedded::start(state.path(), Programs::none()).unwrap();
    let folder = cwd.clone();
    let data = state.path().to_owned();
    service
        .run(move |home| {
            let id = work::register(home, &folder, &[]).unwrap();
            work::finish_setup(home, id).unwrap();
            let scope = Scope::Project {
                machine: home.identity().device_name.clone(),
                project: id.0.to_string(),
            };
            let mut limits = Config::default().limits;
            limits.output_bytes = 256;
            let mut journal = Journal(home);
            let old = system1::read(&journal, &scope).unwrap();
            system1::edit(
                &mut journal,
                &scope,
                old.revision,
                old.computer_revision,
                &Overrides {
                    enabled: Some(true),
                    standalone: Some(true),
                    compress: Some(true),
                    extract: Some(true),
                    limits: Some(limits),
                    ..Overrides::default()
                },
                Some(&data),
            )
            .unwrap()
            .unwrap();
            execution::permit(
                &mut journal,
                "system1.provider",
                orbist_policy::Permission::Allow,
            )
            .unwrap();
        })
        .unwrap();

    let original = noisy();
    let plain = compress(
        &Output {
            stdout: original["stdout"].as_str().unwrap().as_bytes().to_vec(),
            stderr: vec![],
            exit: None,
        },
        256,
        None,
    );
    assert!(
        !String::from_utf8(plain.stdout)
            .unwrap()
            .contains("ok: checkpoint")
    );

    let first = replaced(&hook(state.path(), &cwd, "tool-1"));
    assert!(first.contains("ok: checkpoint"), "{first}");
    assert!(first.contains("error: boom at a.rs:1"));
    assert!(first.len() < 1024 && first.contains("[system1_requery "));

    let seen = server.finish();
    assert_eq!(seen.len(), 1);
    let head = seen[0].head.to_ascii_lowercase();
    assert!(head.contains("authorization: bearer sk-live-canary"));
    let sent: Value = serde_json::from_str(&seen[0].body).unwrap();
    assert_eq!(sent["model"], "tiny");
    let prompt = sent["messages"][0]["content"].as_str().unwrap();
    assert!(prompt.contains(r#""extract":{"blocks":[[150,"ok"],[250,"error"]]}"#));
    assert!(!prompt.contains("work 7") && !prompt.contains("a.rs"));

    let receipts = service
        .run(|home| system1_receipts(&Journal(home)).unwrap())
        .unwrap();
    let attempts: Vec<_> = receipts
        .iter()
        .filter_map(|(op, receipt)| match receipt {
            System1Receipt::Attempt {
                provider,
                model,
                spend,
                price_per_million,
                turn,
                outcome,
                ..
            } => Some((
                op.account.clone(),
                provider.clone(),
                model.clone(),
                spend.input,
                spend.usd_micros,
                *price_per_million,
                turn.clone(),
                outcome.is_ok(),
            )),
            System1Receipt::Delivery { .. } => None,
        })
        .collect();
    assert_eq!(
        attempts,
        [(
            "slot-a".to_owned(),
            "cheapest_slotted".to_owned(),
            "tiny".to_owned(),
            Some(50),
            Some(10),
            Some(150_000),
            Some("gen-7".to_owned()),
            true
        )]
    );

    let second = replaced(&hook(state.path(), &cwd, "tool-2"));
    assert!(!second.contains("ok: checkpoint"));
    assert!(second.contains("error: boom at a.rs:1"));
    assert!(second.contains("[system1_requery "));
    let after = service
        .run(|home| system1_receipts(&Journal(home)).unwrap())
        .unwrap();
    let failed: Vec<_> = after
        .iter()
        .filter_map(|(_, receipt)| match receipt {
            System1Receipt::Attempt { outcome, .. } => Some(outcome.is_ok()),
            System1Receipt::Delivery { .. } => None,
        })
        .collect();
    assert_eq!(failed, [true, false]);
    drop(Vault::remove(
        &DeviceVault::new(state.path()),
        "n03-service-key",
    ));
}
