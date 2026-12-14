use std::{collections::VecDeque, io, path::Path};

use orbist_engine::execution::{
    DriveError, Harness, Opening, Process, Turn, Wire, converse, native_launch, pi_launch,
    prepare_pi_home,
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
    assert!(matches!(refused, Err(DriveError::SignedOut)));
    Ok(())
}

#[test]
fn launch_antigravity_with_private_file_storage() {
    let launch = native_launch(Harness::Antigravity, Path::new("/roots/c"));
    let launch = launch.as_ref();
    assert_eq!(launch.map(|launch| launch.program), Some("agy"));
    assert_eq!(
        launch.map(|launch| launch.arguments.clone()),
        Some(
            ["acp", "--gemini_dir", "/roots/c/.gemini"]
                .map(str::to_owned)
                .to_vec()
        )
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
    assert!(matches!(refused, Err(DriveError::SignedOut)));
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
fn append_instructions_to_the_stock_acp_prompt() -> Result<(), DriveError> {
    let mut wire = Recorded::new(AGY);
    let opening = Opening {
        instructions: Some("scoped rules"),
        ..Opening::in_directory(Path::new("/fixture/work"))
    };
    converse(Harness::Antigravity, &mut wire, &opening, "hi")?;
    let appended = wire
        .sent
        .iter()
        .find(|sent| sent["method"] == "session/new");
    assert_eq!(
        appended
            .map(|sent| sent["params"]["_meta"]["antigravity"]["systemPrompt"]["append"].clone()),
        Some(json!("scoped rules"))
    );
    Ok(())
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

fn live(harness: Harness) -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::var("ORBIST_LIVE_ACCOUNT_ROOT")?;
    let launch = native_launch(harness, Path::new(&root)).ok_or(DriveError::Unsupported)?;
    let work = tempfile::tempdir()?;
    let mut process = Process::spawn(&launch, work.path())?;
    let turn = converse(
        harness,
        &mut process,
        &Opening::in_directory(work.path()),
        "Reply with: ready",
    )?;
    assert_ne!(turn.session, "");
    assert!(turn.reply.to_ascii_lowercase().contains("ready"));
    Ok(())
}

#[test]
#[ignore = "live host: signed-in account root in ORBIST_LIVE_ACCOUNT_ROOT"]
fn drive_live_codex_turn() -> Result<(), Box<dyn std::error::Error>> {
    live(Harness::Codex)
}

#[test]
#[ignore = "live host: signed-in account root in ORBIST_LIVE_ACCOUNT_ROOT"]
fn drive_live_claude_turn() -> Result<(), Box<dyn std::error::Error>> {
    live(Harness::Claude)
}

#[test]
#[ignore = "live host: signed-in account root in ORBIST_LIVE_ACCOUNT_ROOT"]
fn drive_live_antigravity_turn() -> Result<(), Box<dyn std::error::Error>> {
    live(Harness::Antigravity)
}
