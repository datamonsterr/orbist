#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use orbist_domain::projects::NavigationTarget;
use orbist_protocol::{Capture, Command as Intent, LocalReply, LocalRequest, RequestId};
use serde_json::{Value, json};
use support::{Client, agent, coordinator, scratch};

const HOLDS: &str = "read line\nread reply\n";

struct Actions {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    sent: u64,
}

impl Actions {
    fn start(state: &Path, task: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_orbist-headless"))
            .args(["mcp", "--agent", task, "--state"])
            .arg(state)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut actions = Self {
            child,
            input,
            output,
            sent: 0,
        };
        let greeted = actions.request(
            "initialize",
            &json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" },
            }),
        );
        assert!(greeted["result"]["capabilities"]["tools"].is_object());
        actions.write(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        actions
    }

    fn write(&mut self, message: &Value) {
        writeln!(self.input, "{message}").unwrap();
    }

    fn post(&mut self, method: &str, params: &Value) {
        self.sent += 1;
        let id = self.sent;
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
    }

    fn response(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(message["id"], self.sent);
        message
    }

    fn request(&mut self, method: &str, params: &Value) -> Value {
        self.post(method, params);
        self.response()
    }

    fn call(&mut self, name: &str, arguments: &Value) -> Value {
        let called = json!({ "name": name, "arguments": arguments });
        self.request("tools/call", &called)["result"].clone()
    }
}

impl Drop for Actions {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

fn said(result: &Value) -> Value {
    assert_ne!(result["isError"], true, "{result}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn an_agent_uses_the_declared_actions_over_stdio() {
    let dir = scratch("actions");
    let bin = agent(&dir, HOLDS);
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let mut client = Client::connect(&state);
    let accepted = client.call(&LocalRequest::Submit(Intent::Ask {
        request: RequestId("request-1".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("publish it".into()),
    }));
    let LocalReply::Accepted { task } = accepted else {
        panic!("{accepted:?}");
    };
    let mut actions = Actions::start(&state, &task);

    let listed = actions.request("tools/list", &json!({}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "task_create",
            "task_status",
            "task_assign",
            "crew_launch",
            "crew_steer",
            "approval_request",
            "runbook_read",
            "report_publish",
        ]
    );

    let status = said(&actions.call("task_status", &json!({})));
    assert_eq!(status["task"], task);
    assert_eq!(status["status"], "working");

    said(&actions.call("report_publish", &json!({ "body": "half way" })));
    let reported = client.view_after(&LocalRequest::View);
    assert_eq!(reported.turns[0].message, "half way");

    let other = said(&actions.call("task_create", &json!({ "text": "tag it" })));
    assert_ne!(other["task"], task);

    let asked = json!({ "name": "approval_request", "arguments": { "summary": "push tags" } });
    actions.post("tools/call", &asked);
    let pending = client.until(|view| !view.approvals.is_empty());
    assert_eq!(pending.approvals[0].summary, "approval_request: push tags");
    let approve = LocalRequest::Approve {
        approval: pending.approvals[0].id.clone(),
        allow: false,
    };
    assert_eq!(client.call(&approve), LocalReply::Done);
    let decided = actions.response();
    assert_eq!(said(&decided["result"])["allowed"], false);

    let missing = actions.call("task_status", &json!({ "task": "t99" }));
    assert_eq!(missing["isError"], true);
    let stranger = Actions::start(&state, "t99").request("tools/list", &json!({}));
    assert!(stranger["error"].is_object(), "{stranger}");
}
