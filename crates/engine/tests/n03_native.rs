use std::{collections::VecDeque, io, path::Path};

use orbist_engine::execution::{DriveError, Harness, Process, Turn, Wire, converse, native_launch};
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

const CODEX: &str = include_str!("fixtures/native/codex.jsonl");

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
        Path::new("/fixture/work"),
        None,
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

fn live(harness: Harness) -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::var("ORBIST_LIVE_ACCOUNT_ROOT")?;
    let launch = native_launch(harness, Path::new(&root)).ok_or(DriveError::Unsupported)?;
    let work = tempfile::tempdir()?;
    let mut process = Process::spawn(&launch, work.path())?;
    let turn = converse(
        harness,
        &mut process,
        work.path(),
        None,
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
