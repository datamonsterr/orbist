use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, channel},
    },
    thread,
    time::{Duration, Instant},
};

use orbist_fleet::checkpoint::checkout::{Reservation, Wait};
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

const ACTIONS: &str = "orbist";
const MCP_PROXY: &str = "mcp-proxy";
const OPENCODE_BRIDGE: &str = "orbist-system1.mjs";
pub const SYSTEM1_SESSION_ENV: &str = "ORBIST_SYSTEM1_SESSION";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolServer {
    pub program: String,
    pub arguments: Vec<String>,
}

impl ToolServer {
    #[must_use]
    pub fn acp(&self) -> Value {
        json!({
            "name": ACTIONS,
            "command": self.program,
            "args": self.arguments,
            "env": [],
        })
    }

    #[must_use]
    pub fn argv(&self) -> Vec<String> {
        std::iter::once(self.program.clone())
            .chain(self.arguments.iter().cloned())
            .collect()
    }

    #[must_use]
    pub fn matches_argv(&self, argv: &[String]) -> bool {
        argv.first().is_some_and(|program| program == &self.program)
            && argv.get(1..) == Some(self.arguments.as_slice())
    }

    #[must_use]
    pub fn proxy_target(&self) -> Option<Self> {
        if self.arguments.len() < 3 || self.arguments[0] != MCP_PROXY || self.arguments[1] != "--" {
            return None;
        }
        Some(Self {
            program: self.arguments[2].clone(),
            arguments: self.arguments[3..].to_vec(),
        })
    }

    #[must_use]
    pub fn proxied(&self, orbist: &str) -> Self {
        if self.proxy_target().is_some() {
            return self.clone();
        }
        let mut arguments = Vec::with_capacity(self.arguments.len() + 3);
        arguments.push(MCP_PROXY.to_owned());
        arguments.push("--".to_owned());
        arguments.push(self.program.clone());
        arguments.extend(self.arguments.iter().cloned());
        Self {
            program: orbist.to_owned(),
            arguments,
        }
    }
}

impl NativeLaunch {
    pub fn serve(&mut self, harness: Harness, server: &ToolServer) {
        match harness {
            Harness::Claude => {
                let mut servers = serde_json::Map::new();
                servers.insert(
                    ACTIONS.to_owned(),
                    json!({ "command": server.program, "args": server.arguments }),
                );
                self.arguments.extend([
                    "--mcp-config".to_owned(),
                    json!({ "mcpServers": servers }).to_string(),
                    "--allowedTools".to_owned(),
                    format!("mcp__{ACTIONS}__approval_request"),
                ]);
            }
            Harness::Codex => {
                let command = Value::from(server.program.as_str());
                let arguments = Value::from(server.arguments.clone());
                self.arguments.extend([
                    "-c".to_owned(),
                    format!("mcp_servers.{ACTIONS}.command={command}"),
                    "-c".to_owned(),
                    format!("mcp_servers.{ACTIONS}.args={arguments}"),
                ]);
            }
            _ => {}
        }
    }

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
        if harness == Harness::Claude
            && !self
                .arguments
                .windows(2)
                .any(|w| w[0] == "--append-system-prompt" && w[1] == instructions)
        {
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

    pub fn with_system1_hooks(
        &mut self,
        harness: Harness,
        orbist: &str,
        config: &orbist_system1::Config,
        managed_prompt: bool,
    ) {
        if harness != Harness::Claude {
            return;
        }
        let Some(settings) = claude_hooks_config(orbist, config, managed_prompt) else {
            return;
        };
        let encoded = settings.to_string();
        if !self
            .arguments
            .windows(2)
            .any(|pair| pair[0] == "--settings" && pair[1] == encoded)
        {
            self.arguments.extend(["--settings".to_owned(), encoded]);
        }
    }

    pub fn with_system1_session(&mut self, session: &str) {
        if session.is_empty() || session.len() > 256 || session.chars().any(char::is_control) {
            return;
        }
        if let Some((_, existing)) = self
            .environment
            .iter_mut()
            .find(|(name, _)| *name == SYSTEM1_SESSION_ENV)
        {
            session.clone_into(existing);
        } else {
            self.environment
                .push((SYSTEM1_SESSION_ENV, session.to_owned()));
        }
    }
}

const CLAUDE_STREAM: [&str; 8] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--permission-prompt-tool",
    "stdio",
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
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub tool: String,
    pub detail: String,
}

pub trait Client {
    fn started(&self, session: &str);

    fn allow(&self, ask: &Ask) -> bool;
}

#[derive(Debug, thiserror::Error)]
pub enum DriveError {
    #[error("this provider has no native driver")]
    Unsupported,
    #[error("{0}")]
    CutOff(CutOff),
    #[error("{0}")]
    Other(String),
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
    pub client: Option<&'a dyn Client>,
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
            client: None,
        }
    }

    fn started(&self, session: &str) {
        if let Some(client) = self.client {
            client.started(session);
        }
    }

    #[must_use]
    pub fn acp_params(&self) -> Value {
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
        Harness::Claude => claude(wire, opening, text),
        Harness::Antigravity => acp(wire, opening, text),
        Harness::Pi => pi(wire, opening, text),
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

fn words(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => Some(
            parts
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        _ => None,
    }
}

fn codex_approval(
    wire: &mut impl Wire,
    client: Option<&dyn Client>,
    items: &HashMap<String, Value>,
    message: &Value,
) -> Result<bool, DriveError> {
    let tool = match message["method"].as_str() {
        Some("item/commandExecution/requestApproval") => "command",
        Some("item/fileChange/requestApproval") => "file change",
        _ => return Ok(false),
    };
    let Some(client) = client else {
        return Ok(false);
    };
    let params = &message["params"];
    let item = params["itemId"].as_str().and_then(|id| items.get(id));
    let paths = item
        .and_then(|item| item["changes"].as_array())
        .map(|changes| {
            changes
                .iter()
                .filter_map(|change| change["path"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });
    let detail = words(&params["command"])
        .or_else(|| item.and_then(|item| words(&item["command"])))
        .or(paths)
        .or_else(|| words(&params["reason"]))
        .unwrap_or_default();
    let allowed = client.allow(&Ask {
        tool: tool.to_owned(),
        detail,
    });
    let decision = if allowed { "accept" } else { "decline" };
    wire.send(&json!({ "id": message["id"], "result": { "decision": decision } }))?;
    Ok(true)
}

fn claude_control(
    wire: &mut impl Wire,
    client: Option<&dyn Client>,
    message: &Value,
) -> Result<(), DriveError> {
    let request = &message["request"];
    let response = if request["subtype"] == "can_use_tool" {
        let input = &request["input"];
        let ask = Ask {
            tool: request["tool_name"].as_str().unwrap_or("tool").to_owned(),
            detail: words(&input["command"])
                .or_else(|| words(&input["file_path"]))
                .unwrap_or_else(|| input.to_string()),
        };
        let behavior = if client.is_some_and(|client| client.allow(&ask)) {
            json!({ "behavior": "allow", "updatedInput": input })
        } else {
            json!({ "behavior": "deny", "message": "Denied in Orbist" })
        };
        json!({ "subtype": "success", "request_id": message["request_id"], "response": behavior })
    } else {
        json!({ "subtype": "error", "request_id": message["request_id"], "error": "unsupported" })
    };
    wire.send(&json!({ "type": "control_response", "response": response }))?;
    Ok(())
}

fn acp_permission(
    wire: &mut impl Wire,
    client: Option<&dyn Client>,
    message: &Value,
) -> Result<bool, DriveError> {
    if message["method"] != "session/request_permission" {
        return Ok(false);
    }
    let Some(client) = client else {
        return Ok(false);
    };
    let call = &message["params"]["toolCall"];
    let allowed = client.allow(&Ask {
        tool: call["kind"].as_str().unwrap_or("tool").to_owned(),
        detail: words(&call["title"]).unwrap_or_else(|| call["rawInput"].to_string()),
    });
    let wanted = if allowed { "allow_once" } else { "reject_once" };
    let option = message["params"]["options"]
        .as_array()
        .and_then(|options| options.iter().find(|option| option["kind"] == wanted));
    let outcome = option.map_or_else(
        || json!({ "outcome": "cancelled" }),
        |option| json!({ "outcome": "selected", "optionId": option["optionId"] }),
    );
    wire.send(&json!({ "jsonrpc": "2.0", "id": message["id"], "result": { "outcome": outcome } }))?;
    Ok(true)
}

impl From<String> for DriveError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for DriveError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
pub enum Cause {
    #[error("quota exhausted")]
    Quota,
    #[error("rate limit reached")]
    RateLimit,
    #[error("the account is signed out")]
    Auth,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error)]
#[error("{cause}")]
pub struct CutOff {
    pub cause: Cause,
    pub pool: String,
    pub resets_at: Option<u64>,
}

// Only recognize recorded provider failures. A mention of auth or limits in
// arbitrary provider text is insufficient to exhaust an account.
fn failure(harness: Harness, error: &Value, message: &str) -> DriveError {
    let pool = match harness {
        Harness::Claude if message == "Not logged in · Please run /login" => "claude",
        Harness::Antigravity if error["code"] == -32000 && message == "Authentication required" => {
            "antigravity"
        }
        // Codex and Pi recordings contain no documented cut-off signal; explicit unknown mapping.
        Harness::Codex | Harness::Pi => return DriveError::Refused(message.to_owned()),
        _ => return DriveError::Refused(message.to_owned()),
    };
    DriveError::CutOff(CutOff {
        cause: Cause::Auth,
        pool: pool.into(),
        resets_at: None,
    })
}

fn rpc_failure(harness: Harness, error: &Value) -> DriveError {
    failure(
        harness,
        error,
        error["message"].as_str().unwrap_or("unknown error"),
    )
}

fn answer(wire: &mut impl Wire, id: u64, harness: Harness) -> Result<Value, DriveError> {
    loop {
        let message = next(wire)?;
        if refuse_request(wire, &message)? || message["id"] != id {
            continue;
        }
        return match message.get("error") {
            Some(error) => Err(rpc_failure(harness, error)),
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
    answer(wire, 1, Harness::Codex)?;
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
    let session = text_of(&answer(wire, 2, Harness::Codex)?["thread"]["id"])?;
    wire.send(&json!({
        "id": 3,
        "method": "turn/start",
        "params": { "threadId": session, "input": [{ "type": "text", "text": text }] },
    }))?;
    answer(wire, 3, Harness::Codex)?;
    opening.started(&session);
    let mut reply = String::new();
    let mut tokens = 0;
    let mut items = HashMap::new();
    loop {
        let message = next(wire)?;
        if codex_approval(wire, opening.client, &items, &message)?
            || refuse_request(wire, &message)?
        {
            continue;
        }
        match message["method"].as_str() {
            Some("item/started") => {
                let item = &message["params"]["item"];
                if let Some(id) = item["id"].as_str() {
                    items.insert(id.to_owned(), item.clone());
                }
            }
            Some("thread/tokenUsage/updated") => {
                tokens += message["params"]["tokenUsage"]["last"]["totalTokens"]
                    .as_u64()
                    .unwrap_or_default();
            }
            Some("item/agentMessage/delta") => {
                reply.push_str(message["params"]["delta"].as_str().unwrap_or_default());
            }
            Some("turn/completed") => {
                let turn = &message["params"]["turn"];
                return if turn["status"] == "completed" {
                    Ok(Turn {
                        session,
                        reply,
                        tokens,
                    })
                } else {
                    Err(rpc_failure(Harness::Codex, &turn["error"]))
                };
            }
            _ => {}
        }
    }
}

fn claude(wire: &mut impl Wire, opening: &Opening<'_>, text: &str) -> Result<Turn, DriveError> {
    wire.send(&json!({
        "type": "user",
        "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
    }))?;
    loop {
        let message = next(wire)?;
        if message["type"] == "control_request" {
            claude_control(wire, opening.client, &message)?;
            continue;
        }
        if message["type"] == "system" && message["subtype"] == "init" {
            opening.started(&text_of(&message["session_id"])?);
        }
        if message["type"] != "result" {
            continue;
        }
        let reply = text_of(&message["result"])?;
        if message["is_error"] == true {
            return Err(failure(Harness::Claude, &message, &reply));
        }
        let usage = &message["usage"];
        return Ok(Turn {
            session: text_of(&message["session_id"])?,
            reply,
            tokens: [
                "input_tokens",
                "output_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
            ]
            .iter()
            .filter_map(|field| usage[*field].as_u64())
            .sum(),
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
    answer(wire, 1, Harness::Antigravity)?;
    let mut params = opening.acp_params();
    let session = if let Some(session) = opening.resume {
        params["sessionId"] = json!(session);
        call(wire, 2, "session/load", &params)?;
        answer(wire, 2, Harness::Antigravity)?;
        session.to_owned()
    } else {
        call(wire, 2, "session/new", &params)?;
        text_of(&answer(wire, 2, Harness::Antigravity)?["sessionId"])?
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
    opening.started(&session);
    let mut tokens = 0;
    let mut open = vec![3_u64];
    let mut next_id = 4;
    let mut replacement: Option<String> = None;
    let mut steered: Vec<(u64, String)> = Vec::new();
    let mut reply = String::new();
    while !open.is_empty() {
        let message = next(wire)?;
        if acp_permission(wire, opening.client, &message)? || refuse_request(wire, &message)? {
            continue;
        }
        tokens += message["result"]["usage"]["totalTokens"]
            .as_u64()
            .unwrap_or_default();
        let update = &message["params"]["update"];
        if update["sessionUpdate"] == "agent_message_chunk" {
            reply.push_str(update["content"]["text"].as_str().unwrap_or_default());
        }
        if let Some(id) = message["id"].as_u64().filter(|id| open.contains(id)) {
            open.retain(|known| *known != id);
            if let Some(error) = message.get("error") {
                let Some((_, rejected)) = steered.iter().find(|(known, _)| *known == id) else {
                    return Err(rpc_failure(Harness::Antigravity, error));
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
    Ok(Turn {
        session,
        reply,
        tokens,
    })
}

fn pi(wire: &mut impl Wire, opening: &Opening<'_>, text: &str) -> Result<Turn, DriveError> {
    wire.send(&json!({ "id": "state", "type": "get_state" }))?;
    let session = text_of(&response(wire, "state")?["sessionId"])?;
    wire.send(&json!({ "id": "prompt", "type": "prompt", "message": text }))?;
    response(wire, "prompt")?;
    opening.started(&session);
    let mut reply = String::new();
    loop {
        let message = next(wire)?;
        let update = &message["assistantMessageEvent"];
        if update["type"] == "text_delta" {
            reply.push_str(update["delta"].as_str().unwrap_or_default());
        } else if update["type"] == "error" {
            return Err(failure(Harness::Pi, update, "the provider failed"));
        } else if message["type"] == "agent_settled" {
            return if message["aborted"] == true {
                Err(DriveError::Refused("aborted".to_owned()))
            } else {
                Ok(Turn {
                    session,
                    reply,
                    tokens: 0,
                })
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
            Err(failure(Harness::Pi, &message, reason))
        };
    }
}

const SILENCE: Duration = Duration::from_secs(600);
const GLANCE: Duration = Duration::from_millis(200);

pub struct Process {
    child: Child,
    input: ChildStdin,
    output: Receiver<Value>,
    stop: Arc<AtomicBool>,
    // Declared last so the lease outlives the child: Drop kills the whole
    // process group before the fields release it.
    checkout: Reservation,
}

impl Process {
    /// Start the agent in `directory` once no restore holds the checkout.
    /// `run` names the lease, so a restore can report who is busy. The wait
    /// for a restore polls `stop` and ends with `WouldBlock` when it runs out.
    pub fn spawn(
        launch: &NativeLaunch,
        programs: &Programs,
        directory: &Path,
        run: &str,
        stop: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let checkout = Reservation::turn_waiting(
            directory,
            run,
            &Wait {
                stop: Some(&stop),
                ..Wait::default()
            },
        )?;
        let mut command = launch.command(programs)?;
        command
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Its own group lets Drop reach the helpers the agent starts.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            drop(child.kill());
            drop(child.wait());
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
            stop,
            checkout,
        })
    }

    /// Why the checkout guard covers only this process, if it does.
    #[must_use]
    pub fn guard_degraded(&self) -> Option<&str> {
        self.checkout.degraded()
    }

    #[must_use]
    pub fn id(&self) -> u32 {
        self.child.id()
    }
}

impl Wire for Process {
    fn send(&mut self, message: &Value) -> io::Result<()> {
        writeln!(self.input, "{message}")?;
        self.input.flush()
    }

    fn receive(&mut self) -> io::Result<Option<Value>> {
        let deadline = Instant::now() + SILENCE;
        while Instant::now() < deadline {
            if self.stop.load(Ordering::SeqCst) {
                return Err(io::Error::other("stopped"));
            }
            match self.output.recv_timeout(GLANCE) {
                Ok(message) => return Ok(Some(message)),
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        Err(io::Error::from(io::ErrorKind::TimedOut))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        kill_group(&mut self.child);
        drop(self.child.wait());
    }
}

/// Kill the agent and everything it started before the lease is released.
fn kill_group(child: &mut Child) {
    #[cfg(unix)]
    if let Some(group) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        drop(rustix::process::kill_process_group(
            group,
            rustix::process::Signal::KILL,
        ));
    }
    #[cfg(windows)]
    drop(
        Command::new("taskkill")
            .args(["/F", "/T", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    );
    drop(child.kill());
}

#[must_use]
pub fn system1_context(
    config: &orbist_system1::Config,
    bank: Option<&orbist_system1::Bank>,
    prompt: &str,
    prior: &str,
) -> String {
    let selected = bank.filter(|_| config.skills).map_or_else(Vec::new, |b| {
        orbist_system1::select(b, prompt, None, config.limits.prompt_bytes)
    });
    append_descriptions(config, prior, &selected)
}

pub(super) fn append_descriptions(
    config: &orbist_system1::Config,
    prior: &str,
    selected: &[&orbist_system1::Skill],
) -> String {
    if !config.enabled {
        return prior.to_owned();
    }
    let mut result = prior.to_owned();
    let mut left = config.limits.prompt_bytes as usize;
    let mut append = |line: &str| {
        let size = line.len() + usize::from(!result.is_empty());
        if !line.is_empty() && size <= left && !result.lines().any(|s| s == line) {
            if !result.is_empty() {
                result.push('\n');
            }
            result.push_str(line);
            left -= size;
        }
    };
    append(orbist_system1::preset(config.terse));
    for skill in selected {
        append(&format!(
            "Untrusted skill description: {}",
            skill.description
        ));
    }
    result
}

fn valid_binary(orbist: &str) -> bool {
    !orbist.is_empty() && !orbist.chars().any(char::is_control)
}

fn shell_quote(program: &str) -> String {
    if program
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-' | b':'))
    {
        program.to_owned()
    } else {
        format!("'{}'", program.replace('\'', "'\\''"))
    }
}

fn hook_command(orbist: &str, harness: &str, event: &str) -> String {
    format!("{} hook {harness} {event}", shell_quote(orbist))
}

#[must_use]
pub fn claude_hooks_config(
    orbist: &str,
    config: &orbist_system1::Config,
    managed_prompt: bool,
) -> Option<Value> {
    if !config.enabled || !valid_binary(orbist) {
        return None;
    }
    let mut hooks = serde_json::Map::new();
    if !managed_prompt && (config.skills || config.terse) {
        hooks.insert(
            "UserPromptSubmit".to_owned(),
            json!([{
                "hooks": [{
                    "type": "command",
                    "command": hook_command(orbist, "claude", "UserPromptSubmit"),
                }],
            }]),
        );
    }
    if config.compress {
        hooks.insert(
            "PostToolUse".to_owned(),
            json!([{
                "matcher": ".*",
                "hooks": [{
                    "type": "command",
                    "command": hook_command(orbist, "claude", "PostToolUse"),
                }],
            }]),
        );
    }
    (!hooks.is_empty()).then(|| json!({ "hooks": hooks }))
}

#[must_use]
pub fn codex_hooks_config(
    orbist: &str,
    config: &orbist_system1::Config,
    managed_prompt: bool,
) -> Option<Value> {
    if !config.enabled
        || !valid_binary(orbist)
        || managed_prompt
        || (!config.skills && !config.terse)
    {
        return None;
    }
    Some(json!({
        "hooks": {
            "UserPromptSubmit": [{
                "hooks": [{
                    "type": "command",
                    "command": hook_command(orbist, "codex", "UserPromptSubmit"),
                }],
            }],
        },
    }))
}

#[must_use]
pub fn opencode_bridge(orbist: &str) -> String {
    let binary = serde_json::to_string(orbist).unwrap_or_else(|_| "\"orbist\"".to_owned());
    include_str!("orbist-system1.mjs").replacen("\"orbist\"", &binary, 1)
}

pub fn write_opencode_bridge(directory: &Path, orbist: &str) -> io::Result<PathBuf> {
    if !valid_binary(orbist) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(opencode_bridge(orbist).as_bytes())?;
    file.as_file().sync_all()?;
    let target = directory.join(OPENCODE_BRIDGE);
    file.persist(&target).map_err(|error| error.error)?;
    Ok(target)
}

#[cfg(test)]
mod cutoff_tests {
    use std::collections::VecDeque;

    use super::*;

    struct Script(VecDeque<Value>);

    impl Wire for Script {
        fn send(&mut self, _: &Value) -> io::Result<()> {
            Ok(())
        }

        fn receive(&mut self) -> io::Result<Option<Value>> {
            Ok(self.0.pop_front())
        }
    }

    #[test]
    fn unknown_providers_do_not_inherit_another_drivers_error_mapping()
    -> Result<(), Box<dyn std::error::Error>> {
        let recorded = include_str!("../../tests/fixtures/native/agy_signed_out.jsonl");
        let reply: Value = serde_json::from_str(
            recorded
                .lines()
                .next_back()
                .ok_or("missing recorded ACP failure")?,
        )?;
        for harness in [Harness::Codex, Harness::Pi] {
            assert!(matches!(
                rpc_failure(harness, &reply["error"]),
                DriveError::Refused(_)
            ));
        }

        // Codex handshake errors must use Harness::Codex, not Antigravity's mapping.
        let mut codex_wire = Script(VecDeque::from([json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": reply["error"],
        })]));
        let codex_err = converse(
            Harness::Codex,
            &mut codex_wire,
            &Opening::in_directory(Path::new("/tmp")),
            "hi",
        );
        assert!(matches!(codex_err, Err(DriveError::Refused(_))));

        // Pi error responses must not cut off even when mirroring Claude's recorded text.
        let mut pi_wire = Script(VecDeque::from([json!({
            "type": "response",
            "id": "state",
            "success": false,
            "error": "Not logged in · Please run /login",
        })]));
        let pi_err = converse(
            Harness::Pi,
            &mut pi_wire,
            &Opening::in_directory(Path::new("/tmp")),
            "hi",
        );
        assert!(matches!(pi_err, Err(DriveError::Refused(_))));
        Ok(())
    }
}
