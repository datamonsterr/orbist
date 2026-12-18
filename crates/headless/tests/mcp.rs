#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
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
        let arguments = ["mcp", "--agent", task, "--state", state.to_str().unwrap()];
        Self::launch(
            env!("CARGO_BIN_EXE_orbist-headless"),
            &arguments.map(str::to_owned),
        )
    }

    fn launch(program: &str, arguments: &[String]) -> Self {
        let mut child = Command::new(program)
            .args(arguments)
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
        assert!(
            greeted["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("orbist-config")
        );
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
            "project",
        ]
    );

    let status = said(&actions.call("task_status", &json!({})));
    assert_eq!(status["task"], task);
    assert_eq!(status["status"], "working");

    said(&actions.call("report_publish", &json!({ "body": "half way" })));
    let reported = client.view_after(&LocalRequest::View);
    assert_eq!(reported.turns[0].message, "half way");

    let missing = actions.call("task_create", &json!({"text":"tag it"}));
    assert_eq!(missing["isError"], true);
    assert!(missing.to_string().contains("criteria"));
    let blank = actions.call("task_create", &json!({"text":"tag it","criteria":"  "}));
    assert_eq!(blank["isError"], true);
    let other = said(&actions.call(
        "task_create",
        &json!({"text":"tag it","criteria":"Tag exists"}),
    ));
    let child = said(&actions.call("task_status", &json!({"task":other["task"]})));
    assert!(child["note"].as_str().unwrap().contains("Tag exists"));
    assert_ne!(other["task"], task);

    let asked = json!({ "name": "approval_request", "arguments": { "summary": "push tags" } });
    actions.post("tools/call", &asked);
    let pending = client.until(|view| !view.approvals.is_empty());
    assert_eq!(
        pending.approvals[0].summary,
        "Claude wants to use approval_request on push tags"
    );
    let approve = LocalRequest::Approve {
        lifetime: orbist_protocol::local::ApprovalLifetime::Once,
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

fn written(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(content) = fs::read_to_string(path)
            && content.ends_with('\n')
        {
            return content;
        }
        assert!(Instant::now() < deadline, "{}", path.display());
        thread::sleep(Duration::from_millis(20));
    }
}

fn asked(state: &Path) -> String {
    let accepted = Client::connect(state).call(&LocalRequest::Submit(Intent::Ask {
        request: RequestId("request-1".into()),
        target: NavigationTarget::Global,
        capture: Capture::Typed("publish it".into()),
    }));
    let LocalReply::Accepted { task } = accepted else {
        panic!("{accepted:?}");
    };
    task
}

#[test]
fn a_launched_claude_agent_reaches_the_actions_from_its_config() {
    let dir = scratch("launch-claude");
    let config = dir.join("mcp.json");
    let body = format!(
        "previous=\nfor argument in \"$@\"; do\n[ \"$previous\" = --mcp-config ] && printf '%s\\n' \"$argument\" > '{}'\nprevious=$argument\ndone\n{HOLDS}",
        config.display()
    );
    let bin = agent(&dir, &body);
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let task = asked(&state);

    let config: Value = serde_json::from_str(&written(&config)).unwrap();
    let server = &config["mcpServers"]["orbist"];
    let arguments: Vec<String> = serde_json::from_value(server["args"].clone()).unwrap();
    let mut actions = Actions::launch(server["command"].as_str().unwrap(), &arguments);

    let status = said(&actions.call("task_status", &json!({})));
    assert_eq!(status["task"], task);
}

#[test]
fn a_launched_codex_agent_is_configured_with_the_actions() {
    let dir = scratch("launch-codex");
    let arguments = dir.join("arguments");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let program = bin.join("codex");
    let script = format!(
        r#"#!/bin/sh
[ "$1" = --version ] && echo 9.9 && exit 0
# Only record agent launches. The quota reader also starts app-server.
case "$*" in
    *mcp_servers.orbist.command=*) ;;
    *) exit 0 ;;
esac
record='{}'
printf '%s\n' "$@" > "$record.$$" && /bin/mv "$record.$$" "$record"
"#,
        arguments.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let task = asked(&state);

    let launched = written(&arguments);
    assert!(launched.starts_with("app-server\n-c\n"), "{launched}");
    assert!(launched.contains("mcp_servers.orbist.command=\""));
    assert!(launched.contains(&format!("\"--agent\",\"{task}\"]")));
}

#[test]
fn ordered_review_handoff_over_stdio() {
    let dir = scratch("ordered-review");
    let bin = agent(&dir, HOLDS);
    let state = dir.join("home");
    let (_home, _) = coordinator(&state, &bin, &[]);
    let reviewer = asked(&state);
    let mut review = Actions::start(&state, &reviewer);
    let first = said(&review.call(
        "task_create",
        &json!({"text":"prepare","criteria":"Prepared"}),
    ))["task"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = said(&review.call(
        "task_create",
        &json!({"text":"verify","criteria":"Verified"}),
    ))["task"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut prepare = Actions::start(&state, &first);
    let mut verify = Actions::start(&state, &second);
    let publish = "report_publish";
    let opened = said(&review.call(
        publish,
        &json!({"review_order":format!("{first},{second}"),"body":"Check the change"}),
    ));
    let mut report = json!({"reviewer":reviewer,"revision":opened["revision"],"body":"verified","evidence":"checks passed"});
    assert_eq!(said(&verify.call(publish, &report))["released"], false);
    let waiting = said(&review.call("task_status", &json!({})));
    assert_eq!(waiting["review"]["reports"], json!([]));
    assert_eq!(waiting["review"]["ready"], false);
    report.as_object_mut().unwrap().remove("evidence");
    assert_eq!(review.call(publish, &report)["isError"], true);
    report["body"] = json!("prepared");
    report["revision"] = json!("2");
    assert_eq!(prepare.call(publish, &report)["isError"], true);
    report["revision"] = opened["revision"].clone();
    assert_eq!(said(&prepare.call(publish, &report))["released"], true);
    let status = said(&review.call("task_status", &json!({})));
    let handoff = &status["review"];
    assert_eq!(handoff["ready"], true);
    assert_eq!(handoff["reports"][0]["task"], first);
    assert_eq!(handoff["reports"][0]["body"], "prepared");
    assert_eq!(handoff["reports"][1]["task"], second);
    assert_eq!(handoff["reports"][1]["evidence"][0], "checks passed");
    report["body"] = json!("Inspected the diff");
    said(&review.call(publish, &report));
    let view = Client::connect(&state).view_after(&LocalRequest::View);
    assert!(
        view.cards
            .iter()
            .any(|card| card.kind == orbist_protocol::CardKind::Merge
                && card.task == reviewer
                && card.lead.contains("Inspected the diff")
                && card.lead.contains(&reviewer))
    );
}

#[test]
fn diamond_plan_blocks_then_releases_each_node_once() {
    use orbist_protocol::{CrewStatus, PlanStepState};

    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("home");
    let bin = temp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let (_home, _) = coordinator(&state, &bin, &[]);
    let root = asked(&state);
    let mut actions = Actions::start(&state, &root);

    check_missing_criteria(&mut actions);
    let left = said(&actions.call(
        "task_create",
        &json!({"text":"wire api","backlog":"true","criteria":"Pass tests"}),
    ))["task"]
        .as_str()
        .unwrap()
        .to_owned();
    let right = said(&actions.call(
        "task_create",
        &json!({"text":"paint board","backlog":"true","criteria":"Pass tests"}),
    ))["task"]
        .as_str()
        .unwrap()
        .to_owned();
    let join = said(&actions.call(
        "task_create",
        &json!({"text":"ship release","backlog":"true","criteria":"Pass tests"}),
    ))["task"]
        .as_str()
        .unwrap()
        .to_owned();

    let steps = json!([
        {"id": root, "work": "Build schema", "parents": [], "tags": ["core"]},
        {"id": left, "work": "Wire API", "parents": [root], "tags": ["backend"]},
        {"id": right, "work": "Paint board", "parents": [root], "tags": ["ui"]},
        {"id": join, "work": "Ship release", "parents": [left, right], "tags": ["release"]}
    ]);
    let opened = said(&actions.call(
        "crew_launch",
        &json!({"plan": "diamond", "criteria":"Ship diamond", "action": "open", "steps": steps.to_string()}),
    ));
    assert_eq!(opened["ready"], json!([root]));

    assert_eq!(
        actions.call(
            "crew_launch",
            &json!({"task": left,"criteria":"Pass tests"})
        )["isError"],
        true
    );

    let view = Client::connect(&state).view_after(&LocalRequest::View);
    let crew = &view.mates[0].crew;
    let join_view = crew.iter().find(|c| c.task == join).unwrap();
    assert_eq!(join_view.status, CrewStatus::Blocked);
    assert_eq!(join_view.tags, vec!["release"]);
    assert!(!join_view.ready);
    assert!(join_view.backlogged);
    assert!(join_view.note.contains("Pass tests"));
    assert_eq!(join_view.dependencies.len(), 2);
    assert_eq!(
        join_view
            .steps
            .iter()
            .map(|s| s.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Build schema", "Wire API", "Paint board", "Ship release"]
    );
    assert_eq!(join_view.steps[0].state, PlanStepState::Ready);
    assert_eq!(join_view.steps[3].state, PlanStepState::Waiting);

    let revised_steps = json!([
        {"id": root, "work": "Build schema", "parents": [], "tags": ["core"]},
        {"id": left, "work": "Wire API v2", "parents": [root], "tags": ["api"]},
        {"id": right, "work": "Paint board", "parents": [root], "tags": ["ui"]},
        {"id": join, "work": "Ship release", "parents": [left, right], "tags": ["release"]}
    ]);
    let revised = said(&actions.call(
        "crew_launch",
        &json!({"plan": "diamond", "criteria":"Ship diamond", "action": "revise", "steps": revised_steps.to_string()}),
    ));
    assert_eq!(revised["revision"], json!(2));
    let after_revise = Client::connect(&state).view_after(&LocalRequest::View);
    let left_view = after_revise.mates[0]
        .crew
        .iter()
        .find(|c| c.task == left)
        .unwrap();
    assert!(left_view.tags.contains(&"backend".to_owned()));
    assert!(left_view.tags.contains(&"api".to_owned()));
}

fn check_missing_criteria(actions: &mut Actions) {
    for (tool, args) in [
        ("task_create", json!({"text":"missing","backlog":"true"})),
        (
            "crew_launch",
            json!({"plan":"diamond","action":"open","steps":"[]"}),
        ),
        (
            "crew_launch",
            json!({"plan":"diamond","action":"run","criteria":" "}),
        ),
    ] {
        let error = actions.call(tool, &args);
        assert_eq!(error["isError"], true);
        assert!(error.to_string().contains("criteria"));
    }
}
