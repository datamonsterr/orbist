use std::{cell::RefCell, collections::VecDeque, io, path::Path};

use orbist_engine::execution::{
    Ask, Cause, Client, CutOff, DriveError, Harness, Opening, ToolServer, Turn, Wire, converse,
    native_launch, pi_launch, prepare_pi_home,
};
use secrecy::SecretString;
use serde_json::{Value, json};

#[derive(Default)]
struct Recorded {
    replies: VecDeque<Value>,
    sent: Vec<Value>,
}

impl Recorded {
    fn new(fixture: &str) -> Self {
        Self {
            replies: fixture
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect(),
            sent: Vec::new(),
        }
    }
}

impl Wire for Recorded {
    fn send(&mut self, message: &Value) -> io::Result<()> {
        self.sent.push(message.clone());
        Ok(())
    }

    fn receive(&mut self) -> io::Result<Option<Value>> {
        Ok(self.replies.pop_front())
    }
}

const AGY: &str = include_str!("fixtures/native/agy.jsonl");
const AGY_SIGNED_OUT: &str = include_str!("fixtures/native/agy_signed_out.jsonl");
const PI: &str = include_str!("fixtures/native/pi.jsonl");
const CODEX: &str = include_str!("fixtures/native/codex.jsonl");
const CLAUDE: &str = include_str!("fixtures/native/claude.jsonl");
const CLAUDE_SIGNED_OUT: &str = include_str!("fixtures/native/claude_signed_out.jsonl");

#[test]
fn launch_codex_in_its_own_home() {
    let launch = native_launch(Harness::Codex, Path::new("/roots/a"));
    let launch = launch.as_ref();
    assert_eq!(launch.map(|launch| launch.program), Some("codex"));
    assert_eq!(
        launch.map(|launch| launch.environment.clone()),
        Some(vec![("CODEX_HOME", "/roots/a".to_owned())])
    );
}

#[test]
fn drive_recorded_codex_turn() -> Result<(), DriveError> {
    let mut wire = Recorded::new(CODEX);
    let turn = converse(
        Harness::Codex,
        &mut wire,
        &Opening::in_directory(Path::new("/fixture/work")),
        "hi",
    )?;
    assert_eq!(
        turn,
        Turn {
            session: "thread-recorded".to_owned(),
            reply: "Hello there".to_owned(),
            tokens: 0,
        }
    );
    let methods: Vec<&str> = wire
        .sent
        .iter()
        .filter_map(|message| message["method"].as_str())
        .collect();
    assert_eq!(
        methods,
        ["initialize", "initialized", "thread/start", "turn/start"]
    );
    assert!(
        wire.sent
            .iter()
            .any(|message| message["id"] == json!("approval-1") && message["error"].is_object())
    );
    Ok(())
}

#[test]
fn launch_claude_in_its_own_config_dir() {
    let launch = native_launch(Harness::Claude, Path::new("/roots/b"))
        .map(|launch| launch.resuming(Harness::Claude, "earlier"));
    let launch = launch.as_ref();
    assert_eq!(launch.map(|launch| launch.program), Some("claude"));
    assert_eq!(
        launch.map(|launch| launch.environment.clone()),
        Some(vec![("CLAUDE_CONFIG_DIR", "/roots/b".to_owned())])
    );
    assert!(launch.is_some_and(|launch| {
        launch
            .arguments
            .ends_with(&["--resume".to_owned(), "earlier".to_owned()])
    }));
}

#[test]
fn drive_recorded_claude_turn() -> Result<(), DriveError> {
    let work = Path::new("/fixture/work");
    let turn = converse(
        Harness::Claude,
        &mut Recorded::new(CLAUDE),
        &Opening::in_directory(work),
        "hi",
    )?;
    assert_eq!(turn.session, "session-recorded");
    assert_eq!(turn.reply, "Hello there");
    let refused = converse(
        Harness::Claude,
        &mut Recorded::new(CLAUDE_SIGNED_OUT),
        &Opening::in_directory(work),
        "hi",
    );
    assert!(
        matches!(refused, Err(DriveError::CutOff(CutOff {cause: Cause::Auth, pool, resets_at: None})) if pool == "claude")
    );
    Ok(())
}

#[test]
fn login_text_alone_cannot_exhaust_a_pool() -> Result<(), DriveError> {
    let opening = Opening::in_directory(Path::new("/fixture/work"));
    let mut claude = Recorded::new(CLAUDE_SIGNED_OUT);
    claude.replies.back_mut().ok_or("missing result")?["is_error"] = json!(false);
    let turn = converse(Harness::Claude, &mut claude, &opening, "quote the error")?;
    assert_eq!(turn.reply, "Not logged in · Please run /login");

    let mut agy = Recorded::new(AGY_SIGNED_OUT);
    agy.replies.back_mut().ok_or("missing error")?["error"]["code"] = json!(-32602);
    assert!(matches!(
        converse(Harness::Antigravity, &mut agy, &opening, "hi"),
        Err(DriveError::Refused(message)) if message == "Authentication required"
    ));
    Ok(())
}

#[test]
fn launch_antigravity_with_private_file_storage() {
    let root = Path::new("/roots/c");
    let launch = native_launch(Harness::Antigravity, root);
    let launch = launch.as_ref();
    assert_eq!(launch.map(|launch| launch.program), Some("agy"));
    assert_eq!(
        launch.map(|launch| launch.arguments.clone()),
        Some(vec![
            "acp".to_owned(),
            "--gemini_dir".to_owned(),
            root.join(".gemini").display().to_string(),
        ])
    );
    assert_eq!(
        launch.map(|launch| launch.environment.clone()),
        Some(vec![("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1".to_owned())])
    );
}

#[test]
fn drive_recorded_antigravity_turn() -> Result<(), DriveError> {
    let work = Path::new("/fixture/work");
    let turn = converse(
        Harness::Antigravity,
        &mut Recorded::new(AGY),
        &Opening::in_directory(work),
        "hi",
    )?;
    assert_eq!(turn.session, "session-recorded");
    assert_eq!(turn.reply, "Hello there");
    let refused = converse(
        Harness::Antigravity,
        &mut Recorded::new(AGY_SIGNED_OUT),
        &Opening::in_directory(work),
        "hi",
    );
    assert!(
        matches!(refused, Err(DriveError::CutOff(CutOff {cause: Cause::Auth, pool, resets_at: None})) if pool == "antigravity")
    );
    Ok(())
}

#[test]
fn keep_pi_keys_out_of_arguments_and_debug_output() {
    let key = SecretString::from("sk-canary");
    for (provider, id, variable) in [
        ("Grok", "xai", "XAI_API_KEY"),
        ("Kimi Code", "kimi-coding", "KIMI_API_KEY"),
        ("Copilot", "github-copilot", "COPILOT_GITHUB_TOKEN"),
        ("OpenCode Go", "opencode-go", "OPENCODE_API_KEY"),
        ("OpenRouter", "openrouter", "OPENROUTER_API_KEY"),
        (
            "Amazon Bedrock",
            "amazon-bedrock",
            "AWS_BEARER_TOKEN_BEDROCK",
        ),
        ("https://example.test/api", "custom", "ORBIST_PI_API_KEY"),
    ] {
        let launch = pi_launch(provider, Path::new("/roots/d"), Some(key.clone()));
        assert_eq!(launch.arguments, ["--mode", "rpc", "--provider", id]);
        assert_eq!(
            launch.secret.as_ref().map(|secret| secret.0),
            Some(variable)
        );
        assert!(!format!("{launch:?}").contains("sk-canary"));
    }
}

#[test]
fn describe_custom_endpoints_to_pi_without_the_key() -> std::io::Result<()> {
    let root = tempfile::tempdir()?;
    prepare_pi_home("https://example.test/api", "model-x", root.path())?;
    let models = std::fs::read_to_string(root.path().join("models.json"))?;
    assert!(models.contains("https://example.test/api"));
    assert!(models.contains("$ORBIST_PI_API_KEY"));
    Ok(())
}

#[test]
fn drive_recorded_pi_turn() -> Result<(), DriveError> {
    let work = Path::new("/fixture/work");
    let turn = converse(
        Harness::Pi,
        &mut Recorded::new(PI),
        &Opening::in_directory(work),
        "hi",
    )?;
    assert_eq!(turn.session, "session-recorded");
    assert_eq!(turn.reply, "Hello there");
    Ok(())
}

#[test]
fn required_acp_instructions_need_explicit_append_support() -> Result<(), DriveError> {
    for resume in [None, Some("existing-session")] {
        for capability in [
            None,
            Some(json!(false)),
            Some(json!("true")),
            Some(json!({})),
        ] {
            let mut wire = Recorded::new(AGY);
            if let Some(capability) = capability {
                wire.replies[0]["result"]["agentCapabilities"]["_meta"]["antigravity"]["systemPrompt"]
                    ["append"] = capability;
            }
            let opening = Opening {
                resume,
                ..Opening::in_directory(Path::new("/fixture/work"))
            };
            let mut plain = Recorded {
                replies: wire.replies.clone(),
                ..Recorded::default()
            };
            converse(Harness::Antigravity, &mut plain, &opening, "hi")?;
            assert!(plain.sent[1]["params"].get("_meta").is_none());
            let required = Opening {
                instructions: Some("scoped rules"),
                ..opening
            };
            let outcome = converse(Harness::Antigravity, &mut wire, &required, "hi");
            assert!(
                matches!(outcome, Err(DriveError::Refused(message)) if message.contains("systemPrompt.append"))
            );
            assert_eq!(wire.sent.len(), 1);
            assert_eq!(wire.sent[0]["method"], "initialize");
        }
    }
    Ok(())
}

#[test]
fn append_instructions_to_the_stock_acp_prompt() -> Result<(), DriveError> {
    for (resume, method) in [
        (None, "session/new"),
        (Some("existing-session"), "session/load"),
    ] {
        for instructions in [None, Some("scoped rules")] {
            let mut wire = Recorded::new(AGY);
            wire.replies[0]["result"]["agentCapabilities"]["_meta"]["antigravity"]["systemPrompt"]
                ["append"] = json!(true);
            let opening = Opening {
                instructions,
                resume,
                ..Opening::in_directory(Path::new("/fixture/work"))
            };
            converse(Harness::Antigravity, &mut wire, &opening, "hi")?;
            assert_eq!(
                wire.sent[0]["params"]["clientInfo"],
                json!({"name":"orbist","version":env!("CARGO_PKG_VERSION")})
            );
            assert_eq!(wire.sent[1]["method"], method);
            assert_eq!(
                wire.sent[1]["params"]["_meta"]["antigravity"]["systemPrompt"].get("append"),
                instructions.map(Value::from).as_ref()
            );
            assert_eq!(wire.sent[2]["method"], "session/prompt");
        }
    }
    Ok(())
}

#[test]
fn acp_suspension_takes_precedence_over_recoverable_errors() {
    for error in [
        json!({"code":429,"message":"Your account has been suspended"}),
        json!({"code":-32000,"message":"Authentication required","data":{"reason":"ACCESS_SUSPENDED"}}),
    ] {
        let mut wire = Recorded::new(AGY);
        wire.replies[0] = json!({"id":1,"error":error});
        let opening = Opening::in_directory(Path::new("/fixture/work"));
        assert!(matches!(
            converse(Harness::Antigravity, &mut wire, &opening, "hi"),
            Err(DriveError::Suspended)
        ));
        assert_eq!(wire.sent.len(), 1);
    }
}

#[test]
fn steer_an_open_acp_turn_concurrently_or_by_cancelling() -> Result<(), DriveError> {
    for concurrent in [true, false] {
        let done =
            |id: u64| json!({ "jsonrpc": "2.0", "id": id, "result": { "stopReason": "end_turn" } });
        let mut wire = Recorded::new(AGY);
        wire.replies.pop_back();
        wire.replies.extend([done(3), done(4)]);
        let pending = std::cell::Cell::new(Some("test first".to_owned()));
        let steering = || pending.take();
        let opening = Opening {
            concurrent,
            steering: Some(&steering),
            ..Opening::in_directory(Path::new("/fixture/work"))
        };
        converse(Harness::Antigravity, &mut wire, &opening, "build")?;
        let methods: Vec<&str> = wire
            .sent
            .iter()
            .filter_map(|sent| sent["method"].as_str())
            .skip(2)
            .collect();
        let mut expected = vec!["session/prompt"];
        if !concurrent {
            expected.push("session/cancel");
        }
        expected.push("session/prompt");
        assert_eq!(methods, expected);
    }
    Ok(())
}

#[derive(Default)]
struct Watched {
    allows: bool,
    sessions: RefCell<Vec<String>>,
    asked: RefCell<Vec<(String, String)>>,
}

impl Client for Watched {
    fn started(&self, session: &str) {
        self.sessions.borrow_mut().push(session.to_owned());
    }

    fn allow(&self, ask: &Ask) -> bool {
        self.asked
            .borrow_mut()
            .push((ask.tool.clone(), ask.detail.clone()));
        self.allows
    }
}

fn watched(harness: Harness, wire: &mut Recorded, client: &Watched) -> Result<Turn, DriveError> {
    let opening = Opening {
        client: Some(client),
        ..Opening::in_directory(Path::new("/fixture/work"))
    };
    converse(harness, wire, &opening, "hi")
}

#[test]
fn every_driver_reports_its_session_once_the_prompt_is_in() -> Result<(), DriveError> {
    for (harness, fixture, session) in [
        (Harness::Codex, CODEX, "thread-recorded"),
        (Harness::Claude, CLAUDE, "session-recorded"),
        (Harness::Antigravity, AGY, "session-recorded"),
        (Harness::Pi, PI, "session-recorded"),
    ] {
        let client = Watched::default();
        watched(harness, &mut Recorded::new(fixture), &client)?;
        assert_eq!(*client.sessions.borrow(), [session], "{harness:?}");
    }
    Ok(())
}

const CODEX_ASKS: &str = r#"{"id":1,"result":{}}
{"id":2,"result":{"thread":{"id":"t"}}}
{"id":3,"result":{}}
{"id":"a","method":"item/commandExecution/requestApproval","params":{"itemId":"i1","command":"cargo publish"}}
{"method":"item/started","params":{"item":{"id":"i2","type":"fileChange","changes":[{"path":"src/lib.rs"},{"path":"README.md"}]}}}
{"id":"b","method":"item/fileChange/requestApproval","params":{"itemId":"i2"}}
{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"totalTokens":900},"last":{"totalTokens":300}}}}
{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"totalTokens":1100},"last":{"totalTokens":200}}}}
{"method":"turn/completed","params":{"turn":{"status":"completed"}}}"#;

const CLAUDE_ASKS: &str = r#"{"type":"system","subtype":"init","session_id":"s"}
{"type":"control_request","request_id":"a","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo publish"}}}
{"type":"control_request","request_id":"b","request":{"subtype":"mcp_message"}}
{"type":"result","is_error":false,"result":"done","session_id":"s","usage":{"input_tokens":10,"output_tokens":20,"cache_creation_input_tokens":30,"cache_read_input_tokens":40}}"#;

const AGY_ASKS: &str = r#"{"id":1,"result":{}}
{"id":2,"result":{"sessionId":"s"}}
{"id":"a","method":"session/request_permission","params":{"toolCall":{"kind":"execute","title":"cargo publish"},"options":[{"optionId":"always","kind":"allow_always"},{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}}
{"id":3,"result":{"stopReason":"end_turn","usage":{"totalTokens":55}}}"#;

#[test]
fn a_permission_request_is_answered_the_way_the_client_decides() -> Result<(), DriveError> {
    let command = ("command".to_owned(), "cargo publish".to_owned());
    for allows in [true, false] {
        let client = Watched {
            allows,
            ..Watched::default()
        };
        let mut codex = Recorded::new(CODEX_ASKS);
        assert_eq!(watched(Harness::Codex, &mut codex, &client)?.tokens, 500);
        let decision = if allows { "accept" } else { "decline" };
        for id in ["a", "b"] {
            assert!(
                codex
                    .sent
                    .contains(&json!({"id": id, "result": {"decision": decision}}))
            );
        }
        assert_eq!(
            *client.asked.borrow(),
            [
                command.clone(),
                ("file change".to_owned(), "src/lib.rs, README.md".to_owned())
            ]
        );

        let client = Watched {
            allows,
            ..Watched::default()
        };
        let mut claude = Recorded::new(CLAUDE_ASKS);
        assert_eq!(watched(Harness::Claude, &mut claude, &client)?.tokens, 100);
        let response = if allows {
            json!({"behavior": "allow", "updatedInput": {"command": "cargo publish"}})
        } else {
            json!({"behavior": "deny", "message": "Denied in Orbist"})
        };
        assert!(claude.sent.contains(&json!({
            "type": "control_response",
            "response": {"subtype": "success", "request_id": "a", "response": response},
        })));
        assert!(claude.sent.iter().any(|sent| {
            sent["response"]["subtype"] == "error" && sent["response"]["request_id"] == "b"
        }));
        assert_eq!(
            *client.asked.borrow(),
            [("Bash".to_owned(), "cargo publish".to_owned())]
        );

        let client = Watched {
            allows,
            ..Watched::default()
        };
        let mut agy = Recorded::new(AGY_ASKS);
        assert_eq!(watched(Harness::Antigravity, &mut agy, &client)?.tokens, 55);
        let option = if allows { "yes" } else { "no" };
        assert!(agy.sent.contains(&json!({
            "jsonrpc": "2.0",
            "id": "a",
            "result": {"outcome": {"outcome": "selected", "optionId": option}},
        })));
        assert_eq!(
            *client.asked.borrow(),
            [("execute".to_owned(), "cargo publish".to_owned())]
        );
    }
    Ok(())
}

fn actions() -> ToolServer {
    ToolServer {
        program: "/opt/orbist".to_owned(),
        arguments: vec!["mcp".to_owned(), "--agent".to_owned(), "t1".to_owned()],
    }
}

fn served(harness: Harness) -> Vec<String> {
    let mut launch = native_launch(harness, Path::new("/roots/d"));
    if let Some(launch) = &mut launch {
        launch.serve(harness, &actions());
    }
    launch.map_or_else(Vec::new, |launch| launch.arguments)
}

#[test]
fn claude_and_codex_launches_name_the_actions_server() {
    let claude = served(Harness::Claude);
    let config = claude
        .iter()
        .position(|argument| argument == "--mcp-config")
        .and_then(|at| claude.get(at + 1))
        .and_then(|config| serde_json::from_str::<Value>(config).ok());
    assert_eq!(
        config,
        Some(json!({ "mcpServers": { "orbist": {
            "command": "/opt/orbist",
            "args": ["mcp", "--agent", "t1"],
        } } }))
    );
    assert!(claude.ends_with(&[
        "--allowedTools".to_owned(),
        "mcp__orbist__approval_request".to_owned()
    ]));
    assert!(served(Harness::Codex).ends_with(&[
        "-c".to_owned(),
        r#"mcp_servers.orbist.command="/opt/orbist""#.to_owned(),
        "-c".to_owned(),
        r#"mcp_servers.orbist.args=["mcp","--agent","t1"]"#.to_owned(),
    ]));
}

#[test]
fn an_acp_session_opens_with_the_actions_server() -> Result<(), DriveError> {
    let servers = [actions().acp()];
    let mut wire = Recorded::new(AGY);
    let opening = Opening {
        servers: &servers,
        ..Opening::in_directory(Path::new("/fixture/work"))
    };
    converse(Harness::Antigravity, &mut wire, &opening, "hi")?;
    let opened = wire
        .sent
        .iter()
        .find(|message| message["method"] == "session/new");
    assert_eq!(
        opened.map(|message| message["params"]["mcpServers"].clone()),
        Some(json!([{
            "name": "orbist",
            "command": "/opt/orbist",
            "args": ["mcp", "--agent", "t1"],
            "env": [],
        }]))
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn native_lease_names_the_run_without_agent_and_drop_stops_helpers()
-> Result<(), Box<dyn std::error::Error>> {
    use orbist_engine::execution::{Process, Programs};
    use orbist_fleet::checkpoint::{
        CheckpointError,
        checkout::{self, Reservation},
    };
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        thread,
        time::{Duration, Instant},
    };
    if std::env::var_os("ORBIST_TEST_NATIVE_HELPER").is_some() {
        let lock = fs::File::create("helper")?;
        lock.lock()?;
        fs::write("ready", "")?;
        thread::sleep(Duration::from_secs(20));
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    checkout::configure(
        std::env::temp_dir().join(format!("orbist-native-leases-{}", std::process::id())),
    );
    let work = temp.path().join("work");
    fs::create_dir(&work)?;
    let program = temp.path().join("claude");
    fs::write(
        &program,
        r#"#!/bin/sh
ORBIST_TEST_NATIVE_HELPER=1 "$TEST_BINARY" --exact native_lease_names_the_run_without_agent_and_drop_stops_helpers &
wait
"#,
    )?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    let programs = Programs::confined(temp.path(), temp.path());
    let mut launch = native_launch(Harness::Claude, &work).ok_or("missing launch")?;
    launch.serve(
        Harness::Claude,
        &ToolServer {
            program: "orbist".into(),
            arguments: vec!["mcp".into()],
        },
    );
    launch.environment.push((
        "TEST_BINARY",
        std::env::current_exe()?.display().to_string(),
    ));
    let process = Process::spawn(
        &launch,
        &programs,
        &work,
        "conversation",
        std::sync::Arc::default(),
    )?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !work.join("ready").exists() {
        assert!(Instant::now() < deadline, "helper failed to start");
        thread::sleep(Duration::from_millis(10));
    }
    let helper = fs::File::open(work.join("helper"))?;
    assert!(matches!(
        helper.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    assert!(matches!(Reservation::restore(&work, None),
        Err(CheckpointError::Busy(busy)) if busy.runs == ["conversation"]));
    drop(process);
    let _restore = Reservation::restore(&work, None)?;
    loop {
        match helper.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
            Err(fs::TryLockError::WouldBlock) => {
                assert!(Instant::now() < deadline, "helper survived Process::drop");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    Ok(())
}

fn steer_once(wire: &mut Recorded) -> Result<Turn, DriveError> {
    let pending = std::cell::Cell::new(Some("adjust".to_owned()));
    let opening = Opening {
        steering: Some(&|| pending.take()),
        ..Opening::in_directory(Path::new("/fixture/work"))
    };
    converse(Harness::Antigravity, wire, &opening, "build")
}

#[test]
fn unsupported_steer_cancels_once_and_ignores_late_replies() -> Result<(), DriveError> {
    let mut wire = Recorded::new(AGY);
    wire.replies.truncate(3);
    let done = |id| json!({"id":id,"result":{"stopReason":"end_turn","usage":{"totalTokens":7}}});
    let chunk = |session, text| json!({"method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"text":text}}}});
    wire.replies.extend([
        json!({"id":4,"error":{"code":-32600,"message":"Concurrent prompts are not supported"}}),
        chunk("session-recorded", "discard"),
        json!({"id":3,"error":{"code":-32800,"message":"Request cancelled"}}),
        done(3),
        done(4),
        done(99),
        chunk("other", "ignore"),
        chunk("session-recorded", "new"),
        done(5),
    ]);
    let turn = steer_once(&mut wire)?;
    assert_eq!(turn.reply, "new");
    assert_eq!(turn.tokens, 7);
    assert_eq!(wire.sent.len(), 6);
    assert_eq!(wire.sent[4]["method"], "session/cancel");
    assert_eq!(wire.sent[5]["params"]["prompt"][0]["text"], "adjust");
    Ok(())
}

#[test]
fn native_stop_cancels_blocked_checkout_admission_before_launch()
-> Result<(), Box<dyn std::error::Error>> {
    use orbist_engine::execution::{Process, Programs};
    use orbist_fleet::checkpoint::checkout::{self, Reservation};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::Duration,
    };
    checkout::configure(
        std::env::temp_dir().join(format!("orbist-native-leases-{}", std::process::id())),
    );
    let temp = tempfile::tempdir()?;
    let work = temp.path();
    let _restore = Reservation::restore(work, None)?;
    let stop = Arc::new(AtomicBool::new(false));
    let launch = native_launch(Harness::Claude, work).ok_or("missing launch")?;
    let programs = Programs::none().recording();
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(50));
            stop.store(true, Ordering::SeqCst);
        });
        let error = Process::spawn(&launch, &programs, work, "blocked", Arc::clone(&stop)).err();
        assert_eq!(error.map(|e| e.kind()), Some(io::ErrorKind::Interrupted));
    });
    let error = Process::spawn(&launch, &programs, work, "", Arc::default()).err();
    assert_eq!(error.map(|e| e.kind()), Some(io::ErrorKind::InvalidInput));
    assert_eq!(programs.recorded(), Vec::<String>::new());
    Ok(())
}

#[test]
fn steer_failures_are_private_and_never_retried() {
    for (code, reason) in [
        (429, "authentication required"),
        (401, "expired"),
        (-32603, "author unavailable"),
        (-32601, "method not found"),
    ] {
        let mut wire = Recorded::new(AGY);
        wire.replies.truncate(3);
        wire.replies
            .push_back(json!({"id":4,"error":{"code":code,"message":format!("{reason} SECRET")}}));
        let Err(error) = steer_once(&mut wire) else {
            unreachable!()
        };
        assert!(!format!("{error:?} {error}").contains("SECRET"));
        assert!(match code {
            429 => matches!(error, DriveError::RateLimited),
            401 => matches!(error, DriveError::SignedOut),
            _ => matches!(error, DriveError::Refused(_)),
        });
        assert_eq!(wire.sent.len(), 4);
    }
}

#[test]
fn malformed_rpc_never_acknowledges_a_request() {
    for bad in [
        json!({"id":1}),
        json!({"jsonrpc":"1.0","id":1,"result":{}}),
        json!({"id":1,"result":{},"error":{"message":"SECRET"}}),
        json!({"id":1,"method":"request","result":{}}),
    ] {
        let mut wire = Recorded::new(CODEX);
        wire.replies.push_front(bad);
        assert!(matches!(
            watched(Harness::Codex, &mut wire, &Watched::default()),
            Err(DriveError::Protocol)
        ));
        assert_eq!(wire.sent.len(), 1);
    }
}

#[test]
fn codex_filters_foreign_turns_and_handles_overlapping_request_ids() -> Result<(), DriveError> {
    let mut wire = Recorded::new(CODEX);
    wire.replies.push_front(json!({"id":1,"method":"unknown"}));
    wire.replies.insert(
        6,
        json!({"method":"turn/completed","params":{"turn":{"id":"old","status":"completed"}}}),
    );
    wire.replies.insert(
        6,
        json!({"method":"item/agentMessage/delta","params":{"threadId":"other","delta":"SECRET"}}),
    );
    let turn = watched(Harness::Codex, &mut wire, &Watched::default())?;
    assert_eq!(turn.reply, "Hello there");
    assert_eq!(wire.sent[1]["error"]["code"], -32601);
    Ok(())
}

#[test]
fn native_errors_are_classified_without_provider_details() {
    for (harness, frame, rate) in [
        (
            Harness::Claude,
            json!({"type":"result","is_error":true,"result":"rate_limit_error SECRET"}),
            true,
        ),
        (
            Harness::Pi,
            json!({"id":"state","type":"response","success":false,"error":"Invalid API key SECRET"}),
            false,
        ),
        (
            Harness::Codex,
            json!({"id":1,"error":{"message":"SECRET","codexErrorInfo":"usageLimitExceeded"}}),
            true,
        ),
    ] {
        let mut wire = Recorded::new(&frame.to_string());
        let Err(error) = watched(harness, &mut wire, &Watched::default()) else {
            unreachable!()
        };
        assert!(!format!("{error:?} {error}").contains("SECRET"));
        assert!(if rate {
            matches!(error, DriveError::RateLimited)
        } else {
            matches!(error, DriveError::SignedOut)
        });
    }
}

#[test]
fn cancelled_acp_turn_never_finishes_as_success_or_starts_a_late_steer() {
    let mut wire = Recorded::new(AGY);
    wire.replies.truncate(2);
    wire.replies
        .push_back(json!({"id":3,"result":{"stopReason":"cancelled"}}));
    assert!(matches!(steer_once(&mut wire), Err(DriveError::Refused(_))));
    assert_eq!(wire.sent.len(), 3);
}

#[test]
fn concurrent_rejection_after_original_completion_skips_cancel() -> Result<(), DriveError> {
    let mut wire = Recorded::new(AGY);
    wire.replies.truncate(3);
    wire.replies.extend([
        json!({"id":3,"result":{"stopReason":"end_turn"}}),
        json!({"id":4,"error":{"code":-32600,"message":"Concurrent prompts are unsupported"}}),
        json!({"id":5,"result":{"stopReason":"end_turn"}}),
    ]);
    steer_once(&mut wire)?;
    assert_eq!(wire.sent.len(), 5);
    assert_eq!(wire.sent[4]["method"], "session/prompt");
    Ok(())
}

#[test]
fn pi_stops_on_automatic_retry_or_mismatched_command() {
    let mut wire = Recorded::new(PI);
    wire.replies.insert(
        2,
        json!({"type":"auto_retry_start","errorMessage":"429 Too Many Requests SECRET"}),
    );
    assert!(matches!(
        watched(Harness::Pi, &mut wire, &Watched::default()),
        Err(DriveError::RateLimited)
    ));
    assert_eq!(wire.sent.len(), 2);
    let mut wire = Recorded::new(PI);
    wire.replies[0]["command"] = json!("prompt");
    assert!(matches!(
        watched(Harness::Pi, &mut wire, &Watched::default()),
        Err(DriveError::Protocol)
    ));
    assert_eq!(wire.sent.len(), 1);
}
