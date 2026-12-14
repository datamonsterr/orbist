use std::{
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, channel},
    thread,
    time::Duration,
};

use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};

use super::{Harness, Programs, driver_command};

const INHERITED_CREDENTIALS: [&str; 12] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "XAI_API_KEY",
    "KIMI_API_KEY",
    "COPILOT_GITHUB_TOKEN",
    "OPENCODE_API_KEY",
    "OPENROUTER_API_KEY",
    "AWS_BEARER_TOKEN_BEDROCK",
];

#[derive(Debug, Clone)]
pub struct NativeLaunch {
    pub program: &'static str,
    pub arguments: Vec<String>,
    pub environment: Vec<(&'static str, String)>,
    pub secret: Option<(&'static str, SecretString)>,
}

impl NativeLaunch {
    pub fn command(&self, programs: &Programs) -> io::Result<Command> {
        let program = programs
            .resolve(self.program)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let mut command = Command::new(program);
        for name in INHERITED_CREDENTIALS {
            command.env_remove(name);
        }
        command.args(&self.arguments).envs(
            self.environment
                .iter()
                .map(|(name, value)| (*name, value.as_str())),
        );
        if let Some((name, secret)) = &self.secret {
            command.env(name, secret.expose_secret());
        }
        Ok(command)
    }

    #[must_use]
    pub fn instructed(mut self, harness: Harness, instructions: &str) -> Self {
        if harness == Harness::Claude {
            self.arguments
                .extend(["--append-system-prompt".to_owned(), instructions.to_owned()]);
        }
        self
    }

    #[must_use]
    pub fn resuming(mut self, harness: Harness, session: &str) -> Self {
        let flag = match harness {
            Harness::Claude => "--resume",
            Harness::Pi => "--session",
            _ => return self,
        };
        self.arguments.extend([flag.to_owned(), session.to_owned()]);
        self
    }
}

const CLAUDE_STREAM: [&str; 6] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
];

#[must_use]
pub fn native_launch(harness: Harness, root: &Path) -> Option<NativeLaunch> {
    let (program, arguments) = driver_command(harness)?;
    let gemini_directory = root.join(".gemini").display().to_string();
    let root = root.display().to_string();
    let environment = match harness {
        Harness::Codex => vec![("CODEX_HOME", root)],
        Harness::Claude => vec![("CLAUDE_CONFIG_DIR", root)],
        Harness::Antigravity => vec![("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1".to_owned())],
        _ => return None,
    };
    let protocol: Vec<String> = match harness {
        Harness::Claude => CLAUDE_STREAM.map(str::to_owned).to_vec(),
        Harness::Antigravity => vec!["--gemini_dir".to_owned(), gemini_directory],
        _ => Vec::new(),
    };
    Some(NativeLaunch {
        program,
        arguments: arguments
            .iter()
            .map(|&argument| argument.to_owned())
            .chain(protocol)
            .collect(),
        environment,
        secret: None,
    })
}

pub trait Wire {
    fn send(&mut self, message: &Value) -> io::Result<()>;

    fn receive(&mut self) -> io::Result<Option<Value>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub session: String,
    pub reply: String,
}

#[derive(Debug, thiserror::Error)]
pub enum DriveError {
    #[error("this provider has no native driver")]
    Unsupported,
    #[error("the account is signed out")]
    SignedOut,
    #[error("the driver refused: {0}")]
    Refused(String),
    #[error("the driver ended before the turn finished")]
    Ended,
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Clone, Copy)]
pub struct Opening<'a> {
    pub directory: &'a Path,
    pub resume: Option<&'a str>,
    pub instructions: Option<&'a str>,
    pub servers: &'a [Value],
    pub concurrent: bool,
    pub steering: Option<&'a dyn Fn() -> Option<String>>,
}

impl<'a> Opening<'a> {
    #[must_use]
    pub fn in_directory(directory: &'a Path) -> Self {
        Self {
            directory,
            resume: None,
            instructions: None,
            servers: &[],
            concurrent: true,
            steering: None,
        }
    }

    fn acp_params(&self) -> Value {
        let mut params = json!({ "cwd": self.directory, "mcpServers": self.servers });
        if let Some(append) = self.instructions {
            params["_meta"] = json!({ "antigravity": { "systemPrompt": { "append": append } } });
        }
        params
    }
}

pub fn converse(
    harness: Harness,
    wire: &mut impl Wire,
    opening: &Opening<'_>,
    text: &str,
) -> Result<Turn, DriveError> {
    match harness {
        Harness::Codex => codex(wire, opening, text),
        Harness::Claude => claude(wire, text),
        Harness::Antigravity => acp(wire, opening, text),
        Harness::Pi => pi(wire, text),
        _ => Err(DriveError::Unsupported),
    }
}

fn next(wire: &mut impl Wire) -> Result<Value, DriveError> {
    wire.receive()?.ok_or(DriveError::Ended)
}

fn refuse_request(wire: &mut impl Wire, message: &Value) -> Result<bool, DriveError> {
    if message.get("id").is_none() || message.get("method").is_none() {
        return Ok(false);
    }
    wire.send(&json!({
        "jsonrpc": "2.0",
        "id": message["id"],
        "error": { "code": -32601, "message": "refused without an Orbist approval" },
    }))?;
    Ok(true)
}

fn failure(error: &Value) -> DriveError {
    let message = error["message"].as_str().unwrap_or("unknown error");
    if message.to_ascii_lowercase().contains("auth") {
        DriveError::SignedOut
    } else {
        DriveError::Refused(message.to_owned())
    }
}

fn answer(wire: &mut impl Wire, id: u64) -> Result<Value, DriveError> {
    loop {
        let message = next(wire)?;
        if refuse_request(wire, &message)? || message["id"] != id {
            continue;
        }
        return match message.get("error") {
            Some(error) => Err(failure(error)),
            None => Ok(message["result"].clone()),
        };
    }
}

fn text_of(value: &Value) -> Result<String, DriveError> {
    value.as_str().map(str::to_owned).ok_or(DriveError::Ended)
}

fn codex(wire: &mut impl Wire, opening: &Opening<'_>, text: &str) -> Result<Turn, DriveError> {
    wire.send(&json!({
        "id": 1,
        "method": "initialize",
        "params": { "clientInfo": { "name": "orbist", "version": env!("CARGO_PKG_VERSION") } },
    }))?;
    answer(wire, 1)?;
    wire.send(&json!({ "method": "initialized" }))?;
    let directory = opening.directory;
    let (method, mut params) = match opening.resume {
        Some(thread) => (
            "thread/resume",
            json!({ "threadId": thread, "cwd": directory }),
        ),
        None => ("thread/start", json!({ "cwd": directory })),
    };
    if let Some(instructions) = opening.instructions {
        params["developerInstructions"] = json!(instructions);
    }
    wire.send(&json!({ "id": 2, "method": method, "params": params }))?;
    let session = text_of(&answer(wire, 2)?["thread"]["id"])?;
    wire.send(&json!({
        "id": 3,
        "method": "turn/start",
        "params": { "threadId": session, "input": [{ "type": "text", "text": text }] },
    }))?;
    answer(wire, 3)?;
    let mut reply = String::new();
    loop {
        let message = next(wire)?;
        if refuse_request(wire, &message)? {
            continue;
        }
        match message["method"].as_str() {
            Some("item/agentMessage/delta") => {
                reply.push_str(message["params"]["delta"].as_str().unwrap_or_default());
            }
            Some("turn/completed") => {
                let turn = &message["params"]["turn"];
                return if turn["status"] == "completed" {
                    Ok(Turn { session, reply })
                } else {
                    Err(failure(&turn["error"]))
                };
            }
            _ => {}
        }
    }
}

fn claude(wire: &mut impl Wire, text: &str) -> Result<Turn, DriveError> {
    wire.send(&json!({
        "type": "user",
        "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
    }))?;
    loop {
        let message = next(wire)?;
        if message["type"] != "result" {
            continue;
        }
        let reply = text_of(&message["result"])?;
        if message["is_error"] == true {
            return Err(if reply.contains("/login") {
                DriveError::SignedOut
            } else {
                DriveError::Refused(reply)
            });
        }
        return Ok(Turn {
            session: text_of(&message["session_id"])?,
            reply,
        });
    }
}

fn call(wire: &mut impl Wire, id: u64, method: &str, params: &Value) -> Result<(), DriveError> {
    Ok(wire.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?)
}

fn acp(wire: &mut impl Wire, opening: &Opening<'_>, text: &str) -> Result<Turn, DriveError> {
    call(
        wire,
        1,
        "initialize",
        &json!({ "protocolVersion": 1, "clientCapabilities": {} }),
    )?;
    answer(wire, 1)?;
    let mut params = opening.acp_params();
    let session = if let Some(session) = opening.resume {
        params["sessionId"] = json!(session);
        call(wire, 2, "session/load", &params)?;
        answer(wire, 2)?;
        session.to_owned()
    } else {
        call(wire, 2, "session/new", &params)?;
        text_of(&answer(wire, 2)?["sessionId"])?
    };
    drive_prompts(wire, opening, session, text)
}

fn prompt(wire: &mut impl Wire, id: u64, session: &str, text: &str) -> Result<(), DriveError> {
    let params = json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] });
    call(wire, id, "session/prompt", &params)
}

fn cancel(wire: &mut impl Wire, session: &str) -> Result<(), DriveError> {
    let params = json!({ "sessionId": session });
    Ok(wire.send(&json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": params }))?)
}

fn drive_prompts(
    wire: &mut impl Wire,
    opening: &Opening<'_>,
    session: String,
    text: &str,
) -> Result<Turn, DriveError> {
    prompt(wire, 3, &session, text)?;
    let mut open = vec![3_u64];
    let mut next_id = 4;
    let mut replacement: Option<String> = None;
    let mut steered: Vec<(u64, String)> = Vec::new();
    let mut reply = String::new();
    while !open.is_empty() {
        let message = next(wire)?;
        if refuse_request(wire, &message)? {
            continue;
        }
        let update = &message["params"]["update"];
        if update["sessionUpdate"] == "agent_message_chunk" {
            reply.push_str(update["content"]["text"].as_str().unwrap_or_default());
        }
        if let Some(id) = message["id"].as_u64().filter(|id| open.contains(id)) {
            open.retain(|known| *known != id);
            if let Some(error) = message.get("error") {
                let Some((_, rejected)) = steered.iter().find(|(known, _)| *known == id) else {
                    return Err(failure(error));
                };
                replacement = Some(rejected.clone());
                cancel(wire, &session)?;
            }
            if let Some(text) = replacement.take_if(|_| open.is_empty()) {
                prompt(wire, next_id, &session, &text)?;
                open.push(next_id);
                next_id += 1;
            }
        }
        if let Some(text) = opening.steering.and_then(|steering| steering()) {
            if opening.concurrent {
                prompt(wire, next_id, &session, &text)?;
                steered.push((next_id, text));
                open.push(next_id);
                next_id += 1;
            } else {
                cancel(wire, &session)?;
                replacement = Some(text);
            }
        }
    }
    Ok(Turn { session, reply })
}

fn pi(wire: &mut impl Wire, text: &str) -> Result<Turn, DriveError> {
    wire.send(&json!({ "id": "state", "type": "get_state" }))?;
    let session = text_of(&response(wire, "state")?["sessionId"])?;
    wire.send(&json!({ "id": "prompt", "type": "prompt", "message": text }))?;
    response(wire, "prompt")?;
    let mut reply = String::new();
    loop {
        let message = next(wire)?;
        let update = &message["assistantMessageEvent"];
        if update["type"] == "text_delta" {
            reply.push_str(update["delta"].as_str().unwrap_or_default());
        } else if update["type"] == "error" {
            return Err(DriveError::Refused("the provider failed".to_owned()));
        } else if message["type"] == "agent_settled" {
            return if message["aborted"] == true {
                Err(DriveError::Refused("aborted".to_owned()))
            } else {
                Ok(Turn { session, reply })
            };
        }
    }
}

fn response(wire: &mut impl Wire, id: &str) -> Result<Value, DriveError> {
    loop {
        let message = next(wire)?;
        if message["type"] != "response" || message["id"] != id {
            continue;
        }
        return if message["success"] == true {
            Ok(message["data"].clone())
        } else {
            let reason = message["error"].as_str().unwrap_or("unknown error");
            Err(if reason.to_ascii_lowercase().contains("api key") {
                DriveError::SignedOut
            } else {
                DriveError::Refused(reason.to_owned())
            })
        };
    }
}

const SILENCE: Duration = Duration::from_secs(600);

pub struct Process {
    child: Child,
    input: ChildStdin,
    output: Receiver<Value>,
}

impl Process {
    pub fn spawn(launch: &NativeLaunch, programs: &Programs, directory: &Path) -> io::Result<Self> {
        let mut child = launch
            .command(programs)?
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        };
        let (messages, received) = channel();
        thread::spawn(move || {
            BufReader::new(output)
                .lines()
                .map_while(Result::ok)
                .filter_map(|line| serde_json::from_str(&line).ok())
                .try_for_each(|message| messages.send(message))
        });
        Ok(Self {
            child,
            input,
            output: received,
        })
    }
}

impl Wire for Process {
    fn send(&mut self, message: &Value) -> io::Result<()> {
        writeln!(self.input, "{message}")?;
        self.input.flush()
    }

    fn receive(&mut self) -> io::Result<Option<Value>> {
        match self.output.recv_timeout(SILENCE) {
            Ok(message) => Ok(Some(message)),
            Err(RecvTimeoutError::Disconnected) => Ok(None),
            Err(RecvTimeoutError::Timeout) => Err(io::Error::from(io::ErrorKind::TimedOut)),
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}
