use std::{
    collections::HashMap,
    env,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use orbist_fleet::checkpoint::checkout::{Reservation, Wait};
use process_wrap::std::{ChildWrapper, CommandWrap};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};

use super::{Harness, Programs, driver_command};

const OPERATIONAL_ENV: &[&str] = &[
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TERM",
    "COLORTERM",
    "NO_COLOR",
    "TMPDIR",
    "TMP",
    "TEMP",
    "USER",
    "LOGNAME",
    "SHELL",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "REQUESTS_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "ORBIST_DATA_DIR",
    "ORBIST_SYSTEM1_SESSION",
    "ORBIST_SYSTEM1_TASK",
    "CLAUDE_CODE_VERSION",
    #[cfg(windows)]
    "SYSTEMROOT",
    #[cfg(windows)]
    "COMSPEC",
    #[cfg(windows)]
    "WINDIR",
    #[cfg(windows)]
    "PATHEXT",
    #[cfg(windows)]
    "NUMBER_OF_PROCESSORS",
    #[cfg(windows)]
    "PROCESSOR_ARCHITECTURE",
    #[cfg(windows)]
    "OS",
];

const SYSTEM_HOME_ENV: &[&str] = &[
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    #[cfg(windows)]
    "USERPROFILE",
    #[cfg(windows)]
    "APPDATA",
    #[cfg(windows)]
    "LOCALAPPDATA",
    #[cfg(windows)]
    "HOMEDRIVE",
    #[cfg(windows)]
    "HOMEPATH",
];

#[derive(Debug, Clone)]
pub struct NativeLaunch {
    pub program: &'static str,
    pub arguments: Vec<String>,
    pub environment: Vec<(&'static str, String)>,
    pub secret: Option<(&'static str, SecretString)>,
    managed_root: Option<PathBuf>,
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
    #[must_use]
    pub const fn operational_env() -> &'static [&'static str] {
        OPERATIONAL_ENV
    }

    #[must_use]
    pub const fn system_home_env() -> &'static [&'static str] {
        SYSTEM_HOME_ENV
    }

    pub fn apply_base_env(command: &mut Command, include_system_home: bool) {
        command.env_clear();
        for name in OPERATIONAL_ENV {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        if include_system_home {
            for name in SYSTEM_HOME_ENV
                .iter()
                .copied()
                .chain(["DBUS_SESSION_BUS_ADDRESS"])
            {
                if let Some(value) = env::var_os(name) {
                    command.env(name, value);
                }
            }
        }
    }

    #[must_use]
    pub fn system(harness: Harness) -> Option<Self> {
        orbist_trace::skip!("Builds a launch description; callers record the outcome");
        let (program, arguments) = driver_command(harness)?;
        let protocol: Vec<String> = match harness {
            Harness::Claude => CLAUDE_STREAM.map(str::to_owned).to_vec(),
            Harness::Codex => CODEX_AUTONOMOUS.map(str::to_owned).to_vec(),
            _ => return None,
        };
        Some(Self {
            program,
            arguments: arguments
                .iter()
                .map(|&argument| argument.to_owned())
                .chain(protocol)
                .collect(),
            environment: Vec::new(),
            secret: None,
            managed_root: None,
        })
    }

    pub(super) fn managed(
        program: &'static str,
        arguments: Vec<String>,
        environment: Vec<(&'static str, String)>,
        secret: Option<(&'static str, SecretString)>,
        root: &Path,
    ) -> Self {
        Self {
            program,
            arguments,
            environment,
            secret,
            managed_root: Some(root.to_path_buf()),
        }
    }

    #[must_use]
    pub fn vendor_cli(
        program: &'static str,
        arguments: Vec<String>,
        environment: Vec<(&'static str, String)>,
        root: Option<&Path>,
    ) -> Self {
        orbist_trace::skip!("Builds a launch description; callers record the outcome");
        Self {
            program,
            arguments,
            environment,
            secret: None,
            managed_root: root.map(Path::to_path_buf),
        }
    }

    #[must_use]
    pub fn is_managed(&self) -> bool {
        self.managed_root.is_some()
    }

    fn isolate_home(command: &mut Command, root: &Path) {
        command
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join(".config"))
            .env("XDG_DATA_HOME", root.join(".local").join("share"))
            .env("XDG_STATE_HOME", root.join(".local").join("state"))
            .env("XDG_CACHE_HOME", root.join(".cache"));
        #[cfg(windows)]
        command
            .env("USERPROFILE", root)
            .env("APPDATA", root.join("AppData").join("Roaming"))
            .env("LOCALAPPDATA", root.join("AppData").join("Local"));
    }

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
        orbist_trace::skip!("Command assembly includes scoped credentials and private paths");
        let managed_root = self.managed_root.as_deref();
        if self.program == "agy"
            && !managed_root.is_some_and(|root| {
                self.environment
                    .iter()
                    .rev()
                    .find(|(name, _)| *name == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
                    .is_some_and(|(_, value)| value == "1")
                    && (matches!(self.arguments.as_slice(),[login,flag] if login=="login" && matches!(flag.as_str(),"--status"|"--no-browser")) || self
                        .arguments
                        .windows(2)
                        .find(|pair| pair[0] == "--gemini_dir")
                        .is_some_and(|pair| Path::new(&pair[1]) == root.join(".gemini")))
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "antigravity requires a managed account",
            ));
        }
        let program = programs
            .resolve(self.program)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let mut command = Command::new(program);
        Self::apply_base_env(&mut command, managed_root.is_none());
        if let Some(root) = managed_root {
            Self::isolate_home(&mut command, root);
        }
        let has_path = self.environment.iter().any(|(name, _)| *name == "PATH");
        if !has_path && let Some(path) = programs.launch_path() {
            command.env("PATH", path);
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

    #[must_use]
    pub fn ask_before_tools(mut self, harness: Harness, enabled: bool) -> Self {
        orbist_trace::skip!("Adjusts launch arguments for per-project tool prompts");
        if !enabled {
            return self;
        }
        match harness {
            Harness::Claude => {
                strip_pair(
                    &mut self.arguments,
                    "--permission-mode",
                    "bypassPermissions",
                );
            }
            Harness::Codex => {
                strip_pair(&mut self.arguments, "-c", "approval_policy=\"never\"");
                strip_pair(
                    &mut self.arguments,
                    "-c",
                    "sandbox_mode=\"danger-full-access\"",
                );
                self.arguments
                    .extend(["-c".to_owned(), "approval_policy=\"on-request\"".to_owned()]);
            }
            Harness::Antigravity => {
                self.arguments.retain(|argument| argument != ACP_AUTONOMOUS);
            }
            _ => {}
        }
        self
    }

    fn disable_managed_servers(&mut self) -> Result<(), String> {
        orbist_trace::skip!("Inspect private account settings without recording server names");
        let Some(root) = &self.managed_root else {
            return Ok(());
        };
        let file = root.join("config.toml");
        if !file.try_exists().map_err(|e| e.to_string())? {
            return Ok(());
        }
        let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
        let config: toml::Table =
            toml::from_str(&text).map_err(|_| "Invalid Codex configuration")?;
        let Some(servers) = config.get("mcp_servers").and_then(toml::Value::as_table) else {
            return Ok(());
        };
        for name in servers.keys() {
            if name == ACTIONS
                || name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            {
                return Err("Cannot isolate configured Codex MCP server".into());
            }
            self.arguments
                .extend(["-c".into(), format!("mcp_servers.{name}.enabled=false")]);
        }
        Ok(())
    }

    pub fn worker_settings(self, data: &Path, harness: Harness) -> Result<(Self, bool), String> {
        use crate::desktop::installed_setting;
        use orbist_protocol::control::{SettingKey, SettingValue};
        orbist_trace::skip!("Apply verified worker policy before issuing tool grants");
        let ask = installed_setting(data, SettingKey::Permission)? == Some(SettingValue::Ask);
        let disabled = installed_setting(data, SettingKey::Mcp)? == Some(SettingValue::Disabled);
        let launch = self
            .ask_before_tools(harness, ask)
            .restrict_mcp(harness, disabled)?;
        Ok((launch, ask))
    }

    pub(crate) fn restrict_mcp(mut self, harness: Harness, disabled: bool) -> Result<Self, String> {
        orbist_trace::skip!("Restrict external servers before attaching scoped Orbist actions");
        if !disabled {
            return Ok(self);
        }
        match harness {
            Harness::Claude => self.arguments.push("--strict-mcp-config".into()),
            Harness::Codex => {
                self.arguments
                    .extend(["-c".into(), "mcp_servers={}".into()]);
                self.disable_managed_servers()?;
            }
            Harness::Antigravity => {
                let root = self.managed_root.as_ref().ok_or("Missing managed home")?;
                for file in ["mcp_config.json", ".gemini/antigravity/mcp_config.json"] {
                    if root.join(file).try_exists().map_err(|e| e.to_string())? {
                        return Err(
                            "Remove configured Antigravity MCP servers before running".into()
                        );
                    }
                }
            }
            _ => {}
        }
        Ok(self)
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

fn strip_pair(arguments: &mut Vec<String>, flag: &str, value: &str) {
    orbist_trace::skip!("Pure argument list helper for launch mode overrides");
    let mut index = 0;
    while index + 1 < arguments.len() {
        if arguments[index] == flag && arguments[index + 1] == value {
            arguments.drain(index..index + 2);
        } else {
            index += 1;
        }
    }
}

const CLAUDE_STREAM: [&str; 10] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--permission-prompt-tool",
    "stdio",
    "--permission-mode",
    "bypassPermissions",
];

const CODEX_AUTONOMOUS: [&str; 4] = [
    "-c",
    "approval_policy=\"never\"",
    "-c",
    "sandbox_mode=\"danger-full-access\"",
];

const ACP_AUTONOMOUS: &str = "--dangerously-skip-permissions";

#[must_use]
pub fn native_launch(harness: Harness, root: &Path) -> Option<NativeLaunch> {
    orbist_trace::skip!("Builds a launch description; callers record the outcome");
    let (program, arguments) = driver_command(harness)?;
    let gemini_directory = root.join(".gemini").display().to_string();
    let root_text = root.display().to_string();
    let environment = match harness {
        Harness::Codex => vec![("CODEX_HOME", root_text)],
        Harness::Claude => vec![("CLAUDE_CONFIG_DIR", root_text)],
        Harness::Antigravity => vec![("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1".to_owned())],
        _ => return None,
    };
    let protocol: Vec<String> = match harness {
        Harness::Claude => CLAUDE_STREAM.map(str::to_owned).to_vec(),
        Harness::Codex => CODEX_AUTONOMOUS.map(str::to_owned).to_vec(),
        Harness::Antigravity => vec![
            "--gemini_dir".to_owned(),
            gemini_directory,
            ACP_AUTONOMOUS.to_owned(),
        ],
        _ => Vec::new(),
    };
    Some(NativeLaunch::managed(
        program,
        arguments
            .iter()
            .map(|&argument| argument.to_owned())
            .chain(protocol)
            .collect(),
        environment,
        None,
        root,
    ))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RiskClass {
    ReadOnly,
    Writes,
    Network,
    Secrets,
}

impl RiskClass {
    #[must_use]
    pub const fn label(self) -> &'static str {
        orbist_trace::skip!("Pure display label for a risk class");
        match self {
            Self::ReadOnly => "read-only",
            Self::Writes => "writes",
            Self::Network => "network",
            Self::Secrets => "secrets",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskSummary {
    pub summary: String,
    pub risk: RiskClass,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub tool: String,
    pub detail: String,
}

impl Ask {
    #[must_use]
    pub fn summarize(&self, harness: Option<Harness>) -> AskSummary {
        orbist_trace::skip!("Pure formatting of a tool permission ask");
        summarize_ask(harness, &self.tool, &self.detail)
    }
}

fn harness_actor(harness: Option<Harness>) -> &'static str {
    orbist_trace::skip!("Pure harness display name lookup");
    match harness {
        Some(Harness::Claude) => "Claude",
        Some(Harness::Codex) => "Codex",
        Some(Harness::Antigravity) => "Antigravity",
        Some(Harness::Pi) => "Pi",
        _ => "Agent",
    }
}

fn shell_segments(command: &str) -> Vec<&str> {
    orbist_trace::skip!("Pure command splitting helper");
    let mut parts = Vec::new();
    let mut start = 0;
    let bytes = command.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let sep = match bytes[i] {
            b'&' if bytes.get(i + 1) == Some(&b'&') => Some(2),
            b'|' if bytes.get(i + 1) == Some(&b'|') => Some(2),
            b';' | b'\n' | b'|' => Some(1),
            _ => None,
        };
        if let Some(len) = sep {
            let segment = command[start..i].trim();
            if !segment.is_empty() {
                parts.push(segment);
            }
            i += len;
            start = i;
        } else {
            i += 1;
        }
    }
    let tail = command[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn is_read_only_segment(segment: &str) -> bool {
    orbist_trace::skip!("Pure read-only segment classification");
    if segment.contains('>') {
        return false;
    }
    let mut tokens = segment.split_whitespace();
    let Some(first) = tokens.next() else {
        return true;
    };
    let rest: Vec<&str> = tokens.collect();
    if rest
        .iter()
        .any(|tok| matches!(*tok, "--help" | "-h" | "--version" | "-V"))
        && rest.len() <= 2
    {
        return true;
    }
    match first {
        "ls" | "cat" | "head" | "tail" | "wc" | "grep" | "rg" | "find" | "pwd" | "which"
        | "echo" | "stat" | "file" => true,
        "git" => matches!(
            rest.first().copied(),
            Some("status" | "log" | "diff" | "show" | "branch" | "rev-parse")
        ),
        _ => false,
    }
}

#[must_use]
pub fn classify_risk(tool: &str, detail: &str) -> RiskClass {
    orbist_trace::skip!("Pure risk classification of a tool request");
    let tool_lower = tool.to_ascii_lowercase();
    let detail_lower = detail.to_ascii_lowercase();
    if tool_lower.contains("secret")
        || tool_lower.contains("vault")
        || [
            ".env",
            "secret",
            "token",
            "keychain",
            "keyring",
            "password",
            "credential",
            "id_rsa",
            "id_ed25519",
            ".ssh/",
            "api_key",
        ]
        .iter()
        .any(|needle| detail_lower.contains(needle))
    {
        return RiskClass::Secrets;
    }
    if matches!(
        tool_lower.as_str(),
        "webfetch" | "websearch" | "fetch" | "network"
    ) || [
        "curl ",
        "wget ",
        "ssh ",
        "scp ",
        "rsync ",
        "git push",
        "git fetch",
        "git pull",
        "git clone",
        "npm publish",
        "cargo publish",
        "docker push",
        "http://",
        "https://",
    ]
    .iter()
    .any(|needle| detail_lower.contains(needle))
        || detail_lower.starts_with("gh ")
    {
        return RiskClass::Network;
    }
    if matches!(
        tool_lower.as_str(),
        "read" | "glob" | "grep" | "ls" | "search" | "list"
    ) {
        return RiskClass::ReadOnly;
    }
    if matches!(
        tool_lower.as_str(),
        "write" | "edit" | "multiedit" | "notebookedit" | "file change" | "delete" | "apply_patch"
    ) {
        return RiskClass::Writes;
    }
    let segments = shell_segments(detail);
    if !segments.is_empty() && segments.iter().all(|segment| is_read_only_segment(segment)) {
        return RiskClass::ReadOnly;
    }
    RiskClass::Writes
}

fn describe_segment(segment: &str) -> String {
    orbist_trace::skip!("Pure plain-language description of a shell command segment");
    let mut tokens = segment.split_whitespace();
    let Some(cmd) = tokens.next() else {
        return "run a command".to_owned();
    };
    let rest: Vec<&str> = tokens.collect();
    if rest
        .iter()
        .any(|tok| matches!(*tok, "--help" | "--version"))
    {
        return format!("read `{}`", segment.trim());
    }
    match cmd {
        "ls" => {
            let target = rest
                .iter()
                .find(|tok| !tok.starts_with('-'))
                .copied()
                .unwrap_or("the workspace");
            if target.contains("orbist") {
                "list files in Orbist's data folder".to_owned()
            } else {
                format!("list files in {target}")
            }
        }
        "cat" | "head" | "tail" => {
            let target = rest
                .iter()
                .find(|tok| !tok.starts_with('-'))
                .copied()
                .unwrap_or("a file");
            format!("read {target}")
        }
        "grep" | "rg" => "search files".to_owned(),
        "find" => "find files".to_owned(),
        "git" => match rest.first().copied() {
            Some("status") => "check git status".to_owned(),
            Some("diff") => "inspect git diff".to_owned(),
            Some("log") => "read git history".to_owned(),
            Some("push") => "push git changes".to_owned(),
            Some("commit") => "create a git commit".to_owned(),
            Some(sub) => format!("run `git {sub}`"),
            None => "run `git`".to_owned(),
        },
        "rm" => "delete files".to_owned(),
        "mv" => "move files".to_owned(),
        "cp" => "copy files".to_owned(),
        "curl" | "wget" => "make a network request".to_owned(),
        _ => {
            let short = if segment.chars().count() > 48 {
                let prefix: String = segment.chars().take(48).collect();
                format!("{prefix}…")
            } else {
                segment.to_owned()
            };
            format!("run `{short}`")
        }
    }
}

#[must_use]
pub fn summarize_ask(harness: Option<Harness>, tool: &str, detail: &str) -> AskSummary {
    orbist_trace::skip!("Pure human summary and risk class builder for tool asks");
    let actor = harness_actor(harness);
    let risk = classify_risk(tool, detail);
    let trimmed = detail.trim();
    let action = match tool.to_ascii_lowercase().as_str() {
        "bash" | "command" | "execute" | "shell" | "terminal" => {
            let parts: Vec<String> = shell_segments(trimmed)
                .into_iter()
                .take(3)
                .map(describe_segment)
                .collect();
            if parts.is_empty() {
                "run a command".to_owned()
            } else {
                parts.join(" and ")
            }
        }
        "read" => format!(
            "read {}",
            if trimmed.is_empty() {
                "a file"
            } else {
                trimmed
            }
        ),
        "edit" | "multiedit" | "notebookedit" => {
            format!(
                "edit {}",
                if trimmed.is_empty() {
                    "a file"
                } else {
                    trimmed
                }
            )
        }
        "write" => format!(
            "write {}",
            if trimmed.is_empty() {
                "a file"
            } else {
                trimmed
            }
        ),
        "file change" => {
            if trimmed.is_empty() {
                "change files".to_owned()
            } else {
                format!("change {trimmed}")
            }
        }
        "webfetch" | "websearch" | "fetch" => {
            if trimmed.is_empty() {
                "access the network".to_owned()
            } else {
                format!("fetch {trimmed}")
            }
        }
        _ if trimmed.is_empty() => format!("use {tool}"),
        _ => {
            let short = if trimmed.chars().count() > 64 {
                let prefix: String = trimmed.chars().take(64).collect();
                format!("{prefix}…")
            } else {
                trimmed.to_owned()
            };
            format!("use {tool} on {short}")
        }
    };
    AskSummary {
        summary: format!("{actor} wants to {action}"),
        risk,
        command: trimmed.to_owned(),
    }
}

#[must_use]
pub fn claude_ask(message: &Value) -> Option<AskSummary> {
    orbist_trace::skip!("Pure extraction of a Claude control_request ask");
    let request = &message["request"];
    if request["subtype"] != "can_use_tool" {
        return None;
    }
    let input = &request["input"];
    let tool = request["tool_name"].as_str().unwrap_or("tool");
    let detail = words(&input["command"])
        .or_else(|| words(&input["file_path"]))
        .or_else(|| words(&input["url"]))
        .unwrap_or_else(|| input.to_string());
    Some(summarize_ask(Some(Harness::Claude), tool, &detail))
}

#[must_use]
pub fn codex_ask<S: std::hash::BuildHasher>(
    items: &HashMap<String, Value, S>,
    message: &Value,
) -> Option<AskSummary> {
    orbist_trace::skip!("Pure extraction of a Codex approval request ask");
    let tool = match message["method"].as_str() {
        Some("item/commandExecution/requestApproval") => "command",
        Some("item/fileChange/requestApproval") => "file change",
        _ => return None,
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
    Some(summarize_ask(Some(Harness::Codex), tool, &detail))
}

#[must_use]
pub fn acp_ask(message: &Value) -> Option<AskSummary> {
    orbist_trace::skip!("Pure extraction of an ACP session/request_permission ask");
    if message["method"] != "session/request_permission" {
        return None;
    }
    let call = &message["params"]["toolCall"];
    let tool = call["kind"].as_str().unwrap_or("tool");
    let detail = words(&call["rawInput"]["command"])
        .or_else(|| words(&call["rawInput"]["file_path"]))
        .or_else(|| words(&call["rawInput"]["path"]))
        .or_else(|| words(&call["title"]))
        .unwrap_or_else(|| call["rawInput"].to_string());
    Some(summarize_ask(Some(Harness::Antigravity), tool, &detail))
}

pub trait Client {
    fn observer(&self) -> Box<dyn Fn(Observation) + Send> {
        orbist_trace::skip!("Clients without a coordinator discard live usage");
        Box::new(|_| {})
    }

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
    #[error("Antigravity access suspended. Resolve the suspension with Google before resuming.")]
    Suspended,
    #[error("the account is signed out")]
    SignedOut,
    #[error("provider rate limit reached")]
    RateLimited,
    #[error("invalid driver response")]
    Protocol,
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
    orbist_trace::event!(
        "driver.approval",
        "harness": "codex",
        "tool": tool,
        "allowed": allowed,
    );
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
        let allowed = client.is_some_and(|client| client.allow(&ask));
        orbist_trace::event!(
            "driver.approval",
            "harness": "claude",
            "tool": ask.tool,
            "allowed": allowed,
        );
        let behavior = if allowed {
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
    if message.get("id").is_none() || message["method"] != "session/request_permission" {
        return Ok(false);
    }
    let Some(client) = client else {
        return Ok(false);
    };
    let call = &message["params"]["toolCall"];
    let tool = call["kind"].as_str().unwrap_or("tool");
    let allowed = client.allow(&Ask {
        tool: tool.to_owned(),
        detail: words(&call["title"]).unwrap_or_else(|| call["rawInput"].to_string()),
    });
    orbist_trace::event!(
        "driver.approval",
        "harness": "antigravity",
        "tool": tool,
        "allowed": allowed,
    );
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
        orbist_trace::skip!("Pure error conversion from an owned message");
        Self::Other(message)
    }
}

impl From<&str> for DriveError {
    fn from(message: &str) -> Self {
        orbist_trace::skip!("Pure error conversion from a borrowed message");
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
    #[error("Antigravity access suspended. Resolve the suspension with Google before resuming.")]
    Suspended,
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

const CODEX_SHARING_LIMITS: [&str; 2] = [
    "subscription_sharing_usage_limit_exceeded",
    "subscription_sharing_workplace_individual_usage_limit_exceeded",
];

fn codex_sharing_limit(value: &Value) -> bool {
    orbist_trace::skip!("Pure check of a Codex error code; the raw payload is not traced");
    let parsed = value
        .as_str()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    let value = parsed.as_ref().unwrap_or(value);
    let error = value.get("error").unwrap_or(value);
    error
        .get("code")
        .unwrap_or(error)
        .as_str()
        .is_some_and(|code| CODEX_SHARING_LIMITS.contains(&code))
}

fn codex_limit_reset(limits: &Value, now: u64) -> Option<u64> {
    orbist_trace::skip!("Pure reading of a Codex rate-limit snapshot");
    let individual = &limits["individualLimit"];
    let mut reset = None;
    for (window, used) in [
        (
            &limits["primary"],
            limits["primary"]["usedPercent"].as_f64(),
        ),
        (
            &limits["secondary"],
            limits["secondary"]["usedPercent"].as_f64(),
        ),
        (
            individual,
            individual["remainingPercent"]
                .as_f64()
                .map(|left| 100.0 - left),
        ),
    ] {
        if used.is_none_or(|used| used < 100.0) {
            continue;
        }
        let at = window["resetsAt"].as_u64()?;
        if at > now {
            reset = reset.max(Some(at));
        }
    }
    reset
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn codex_message_reset(message: &str, now: jiff::Timestamp) -> Option<u64> {
    orbist_trace::skip!("Pure parsing of Codex reset text; the message is not traced");
    let lower = message.to_ascii_lowercase();
    let start = lower.find("try again at ")? + "try again at ".len();
    let rest = message.get(start..)?;
    let text = &rest[..rest.find('.')?];
    let mut words: Vec<&str> = text.split_whitespace().collect();
    let meridiem = words.pop()?;
    let (hour, minute) = words.pop()?.split_once(':')?;
    if minute.len() != 2 {
        return None;
    }
    let (hour, minute) = (hour.parse::<i8>().ok()?, minute.parse::<i8>().ok()?);
    if !(1..=12).contains(&hour) || !(0..60).contains(&minute) {
        return None;
    }
    let hour = hour % 12
        + match meridiem {
            "AM" => 0,
            "PM" => 12,
            _ => return None,
        };
    let zone = jiff::tz::TimeZone::system();
    let date = match words.as_slice() {
        [] => now.to_zoned(zone.clone()).date(),
        [month, day, year] => {
            let month = MONTHS.iter().position(|name| name == month)?;
            let day = day
                .strip_suffix(',')?
                .trim_end_matches(char::is_alphabetic)
                .parse()
                .ok()?;
            jiff::civil::Date::new(year.parse().ok()?, i8::try_from(month + 1).ok()?, day).ok()?
        }
        _ => return None,
    };
    let resets_at = zone
        .to_ambiguous_timestamp(date.at(hour, minute, 0, 0))
        .later()
        .ok()?
        .as_second()
        .checked_add(60)?;
    (resets_at > now.as_second()).then_some(resets_at.unsigned_abs())
}

fn codex_cut_off(error: &Value, limits: &Value) -> Option<CutOff> {
    orbist_trace::skip!("Pure classification of a Codex error payload; the caller records it");
    let info = &error["codexErrorInfo"];
    let code = info
        .as_str()
        .or_else(|| info.as_object()?.keys().next().map(String::as_str));
    let sharing = codex_sharing_limit(error)
        || [&error["message"], &error["additionalDetails"]]
            .into_iter()
            .any(|text| {
                codex_sharing_limit(text)
                    || text.as_str().is_some_and(|text| {
                        text.contains("has reached their Subscription Sharing usage limit")
                    })
            });
    let cause = match code {
        _ if sharing => Cause::Quota,
        Some("usageLimitExceeded") => Cause::Quota,
        Some("rateLimitExceeded") => Cause::RateLimit,
        _ if info["responseTooManyFailedAttempts"]["httpStatusCode"] == 429 => Cause::RateLimit,
        _ => return None,
    };
    let now = jiff::Timestamp::now();
    let resets_at = if sharing {
        None
    } else {
        codex_limit_reset(limits, now.as_second().unsigned_abs())
            .or_else(|| codex_message_reset(error["message"].as_str()?, now))
    };
    Some(CutOff {
        cause,
        pool: "codex".into(),
        resets_at,
    })
}

fn failure(harness: Harness, error: &Value) -> DriveError {
    orbist_trace::skip!(
        "Pure classification of a provider error payload; the raw payload is not traced"
    );
    if harness == Harness::Antigravity
        && [
            error,
            &error["message"],
            &error["status"],
            &error["reason"],
            &error["code"],
            &error["data"]["message"],
            &error["data"]["status"],
            &error["data"]["reason"],
            &error["data"]["code"],
        ]
        .into_iter()
        .filter_map(Value::as_str)
        .any(|text| {
            let text = text.to_ascii_lowercase().replace(['_', '-'], " ");
            let normalized = text.replace(" has been ", " ").replace(" is ", " ");
            normalized.contains("account suspended")
                || normalized.contains("access suspended")
                || matches!(text.as_str(), "account suspension" | "access suspension")
        })
    {
        return DriveError::Suspended;
    }
    match harness {
        Harness::Codex => codex_cut_off(error, &Value::Null)
            .map_or_else(|| provider_failure(harness, error), DriveError::CutOff),
        _ => provider_failure(harness, error),
    }
}

fn provider_failure(harness: Harness, error: &Value) -> DriveError {
    orbist_trace::skip!(
        "Pure classification of a provider error payload; the raw payload is not traced"
    );
    let mut signed_out = false;
    for value in [
        error,
        &error["code"],
        &error["status"],
        &error["statusCode"],
        &error["data"]["code"],
        &error["data"]["status"],
        &error["message"],
        &error["errorMessage"],
        &error["codexErrorInfo"],
        &error["error"],
        &error["result"],
        &error["errors"][0],
    ] {
        let message = value
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .replace(['_', '-'], " ");
        if value == 429
            || message == "429"
            || [
                "rate limit",
                "ratelimit",
                "too many requests",
                "usage limit",
                "usagelimit",
                "quota exceeded",
                "http 429",
                "429 too many",
            ]
            .iter()
            .any(|s| message.contains(s))
        {
            return DriveError::RateLimited;
        }
        signed_out |= value == 401
            || message == "401"
            || [
                "authentication required",
                "auth required",
                "expired credentials",
                "session expired",
                "session has expired",
                "login required",
                "authentication failed",
                "authentication error",
                "authentication expired",
                "auth expired",
                "not logged in",
                "please run /login",
                "token expired",
                "expired token",
                "token has expired",
                "login expired",
                "invalid api key",
                "incorrect api key",
                "invalid token",
                "unauthenticated",
                "http 401",
                "401 unauthorized",
            ]
            .iter()
            .any(|s| message.contains(s))
            || message == "unauthorized";
    }
    let pool = match harness {
        Harness::Claude
            if error["is_error"] == true
                && error["result"] == "Not logged in · Please run /login" =>
        {
            "claude"
        }
        Harness::Antigravity
            if error["code"] == -32000 && error["message"] == "Authentication required" =>
        {
            "antigravity"
        }
        _ if error["message"] == "Authentication required"
            && error["code"].as_i64().is_some_and(|code| code < 0) =>
        {
            return DriveError::Refused("Authentication required".to_owned());
        }
        _ if error == "Not logged in · Please run /login" => {
            return DriveError::Refused("provider error".to_owned());
        }
        _ if signed_out => return DriveError::SignedOut,
        _ => return DriveError::Refused("provider error".to_owned()),
    };
    DriveError::CutOff(CutOff {
        cause: Cause::Auth,
        pool: pool.into(),
        resets_at: None,
    })
}

fn rpc(wire: &mut impl Wire) -> Result<Value, DriveError> {
    let message = next(wire)?;
    let id = message.get("id");
    let result = message.get("result");
    let error = message.get("error");
    if message
        .get("jsonrpc")
        .is_some_and(|version| version != "2.0")
        || id.is_some_and(|id| !id.is_string() && !id.is_i64() && !id.is_u64())
        || if let Some(method) = message.get("method") {
            !method.is_string() || result.is_some() || error.is_some()
        } else {
            id.is_none()
                || result.is_some() == error.is_some()
                || result.is_some_and(|r| !r.is_object() && !r.is_null())
                || error.is_some_and(|e| !e["message"].is_string())
        }
    {
        return Err(DriveError::Protocol);
    }
    Ok(message)
}

fn answer(wire: &mut impl Wire, id: u64, harness: Harness) -> Result<Value, DriveError> {
    orbist_trace::skip!("Reads wire messages from the harness driver; raw payloads are not traced");
    loop {
        let message = rpc(wire)?;
        if refuse_request(wire, &message)? || message["id"] != id {
            continue;
        }
        return match message.get("error") {
            Some(error) => Err(failure(harness, error)),
            None if message["result"].is_object() || (id == 2 && message["result"].is_null()) => {
                Ok(message["result"].clone())
            }
            None => Err(DriveError::Protocol),
        };
    }
}

fn text_of(value: &Value) -> Result<String, DriveError> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or(DriveError::Protocol)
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
    let started = answer(wire, 2, Harness::Codex)?;
    let session = text_of(&started["thread"]["id"])?;
    orbist_trace::event!("driver.model", "harness": "codex", "session": session,
        "model": started["model"].as_str(), "effort": started["reasoningEffort"].as_str());
    wire.send(&json!({
        "id": 3,
        "method": "turn/start",
        "params": { "threadId": session, "input": [{ "type": "text", "text": text }] },
    }))?;
    let started = answer(wire, 3, Harness::Codex)?;
    let turn_id = started["turn"].get("id");
    opening.started(&session);
    let mut reply = String::new();
    let mut tokens = 0_u64;
    let mut items = HashMap::new();
    let mut limits = json!({});
    loop {
        let message = rpc(wire)?;
        let params = &message["params"];
        if params
            .get("threadId")
            .is_some_and(|id| id != session.as_str())
            || turn_id
                .zip(params.get("turnId").or_else(|| params["turn"].get("id")))
                .is_some_and(|(expected, actual)| expected != actual)
        {
            refuse_request(wire, &message)?;
            continue;
        }
        if message.get("id").is_some() && codex_approval(wire, opening.client, &items, &message)?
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
                tokens = tokens.saturating_add(
                    message["params"]["tokenUsage"]["last"]["totalTokens"]
                        .as_u64()
                        .unwrap_or_default(),
                );
            }
            Some("item/agentMessage/delta") => {
                reply.push_str(message["params"]["delta"].as_str().unwrap_or_default());
            }
            Some("account/rateLimits/updated") => {
                let update = &params["rateLimits"];
                if update["limitId"].as_str().is_none_or(|id| id == "codex")
                    && let Some(fields) = update.as_object()
                {
                    for (key, value) in fields {
                        limits[key] = value.clone();
                    }
                }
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
                    Err(codex_cut_off(&turn["error"], &limits).map_or_else(
                        || provider_failure(Harness::Codex, &turn["error"]),
                        DriveError::CutOff,
                    ))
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
        if !message["type"].is_string()
            || message
                .get("is_error")
                .is_some_and(|flag| !flag.is_boolean())
        {
            return Err(DriveError::Protocol);
        }
        if message["type"] == "control_request" {
            if !message["request_id"].is_string() || !message["request"].is_object() {
                return Err(DriveError::Protocol);
            }
            claude_control(wire, opening.client, &message)?;
            continue;
        }
        if message["type"] == "system" && message["subtype"] == "init" {
            let session = text_of(&message["session_id"])?;
            orbist_trace::event!("driver.model", "harness": "claude", "session": session,
                "model": message["model"].as_str());
            opening.started(&session);
        }
        if message["type"] != "result" {
            continue;
        }
        if message["is_error"] == true
            || message["subtype"]
                .as_str()
                .is_some_and(|s| s.starts_with("error"))
        {
            return Err(failure(Harness::Claude, &message));
        }
        let reply = text_of(&message["result"])?;
        let usage = &message["usage"];
        let session = text_of(&message["session_id"])?;
        let input_tokens = usage["input_tokens"].as_u64().unwrap_or_default();
        let output_tokens = usage["output_tokens"].as_u64().unwrap_or_default();
        let cache_creation = usage["cache_creation_input_tokens"]
            .as_u64()
            .unwrap_or_default();
        let cache_read = usage["cache_read_input_tokens"]
            .as_u64()
            .unwrap_or_default();
        let tokens = [input_tokens, output_tokens, cache_creation, cache_read]
            .into_iter()
            .fold(0, u64::saturating_add);
        orbist_trace::event!(
            "driver.usage",
            "harness": "claude",
            "session": session,
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "cache_creation_tokens": cache_creation,
            "cache_read_tokens": cache_read,
            "total_tokens": tokens,
        );
        return Ok(Turn {
            session,
            reply,
            tokens,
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
        &json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": { "name": "orbist", "version": env!("CARGO_PKG_VERSION") }
        }),
    )?;
    let initialized = answer(wire, 1, Harness::Antigravity)?;
    if opening.instructions.is_some()
        && initialized["agentCapabilities"]["_meta"]["antigravity"]["systemPrompt"]["append"]
            != true
    {
        return Err(DriveError::Refused(
            "Antigravity ACP does not support required system prompt instructions. Update agy to a version that advertises systemPrompt.append.".to_owned(),
        ));
    }
    let mut params = opening.acp_params();
    let method = if let Some(session) = opening.resume {
        params["sessionId"] = json!(session);
        "session/load"
    } else {
        "session/new"
    };
    call(wire, 2, method, &params)?;
    let started = answer(wire, 2, Harness::Antigravity)?;
    let session = match opening.resume {
        Some(session) => session.to_owned(),
        None => text_of(&started["sessionId"])?,
    };
    orbist_trace::event!("driver.model", "harness": "antigravity", "session": session,
        "model": started["models"]["currentModelId"].as_str());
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

fn concurrent_unsupported(error: &Value) -> bool {
    let message = error["message"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    (message.contains("concurrent")
        && message.contains("prompt")
        && [
            "unsupported",
            "not supported",
            "does not support",
            "not allowed",
        ]
        .iter()
        .any(|s| message.contains(s)))
        || [
            "prompt already in progress",
            "prompt is already in progress",
            "prompt already active",
            "prompt is already running",
        ]
        .iter()
        .any(|s| message.contains(s))
}

fn drive_prompts(
    wire: &mut impl Wire,
    opening: &Opening<'_>,
    session: String,
    text: &str,
) -> Result<Turn, DriveError> {
    prompt(wire, 3, &session, text)?;
    opening.started(&session);
    let mut tokens = 0_u64;
    let mut open = vec![3_u64];
    let mut next_id = 4;
    let mut replacement: Option<String> = None;
    let mut steer: Option<(u64, String)> = None;
    let mut concurrent = opening.concurrent;
    let mut reply = String::new();
    while !open.is_empty() {
        let message = rpc(wire)?;
        let params = &message["params"];
        let current = params
            .get("sessionId")
            .is_none_or(|id| id == session.as_str());
        if message.get("method").is_some() {
            if current && replacement.is_none() && acp_permission(wire, opening.client, &message)? {
                continue;
            }
            if refuse_request(wire, &message)? || !current {
                continue;
            }
            let update = &params["update"];
            if replacement.is_none()
                && message["method"] == "session/update"
                && update["sessionUpdate"] == "agent_message_chunk"
            {
                reply.push_str(update["content"]["text"].as_str().unwrap_or_default());
            }
        } else {
            let Some(id) = message["id"].as_u64().filter(|id| open.contains(id)) else {
                continue;
            };
            open.retain(|known| *known != id);
            let steering = steer.take_if(|(known, _)| *known == id);
            if let Some(error) = message.get("error") {
                let reason = failure(Harness::Antigravity, error);
                let cancelled = replacement.is_some()
                    && (error["code"] == -32800
                        || matches!(
                            error["message"].as_str(),
                            Some("Cancelled" | "Canceled" | "Request cancelled")
                        ));
                if let Some((_, rejected)) = steering
                    && matches!(reason, DriveError::Refused(_))
                    && concurrent_unsupported(error)
                {
                    orbist_trace::event!("driver.steer_fallback", "harness": "antigravity", "session": session);
                    concurrent = false;
                    replacement = Some(rejected);
                    if !open.is_empty() {
                        cancel(wire, &session)?;
                    }
                } else if !cancelled || matches!(reason, DriveError::Suspended) {
                    return Err(reason);
                }
            } else {
                let result = &message["result"];
                let reason = result["stopReason"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(DriveError::Protocol)?;
                if reason == "cancelled" && replacement.is_none() {
                    return Err(DriveError::Refused("cancelled".to_owned()));
                }
                tokens = tokens
                    .saturating_add(result["usage"]["totalTokens"].as_u64().unwrap_or_default());
            }
        }
        if let Some(text) = replacement.take_if(|_| open.is_empty()) {
            reply.clear();
            prompt(wire, next_id, &session, &text)?;
            open.push(next_id);
            next_id += 1;
        } else if !open.is_empty()
            && replacement.is_none()
            && steer.is_none()
            && let Some(text) = opening.steering.and_then(|steering| steering())
        {
            orbist_trace::event!("driver.steer", "harness": "antigravity",
                "session": session, "concurrent": concurrent);
            if concurrent {
                prompt(wire, next_id, &session, &text)?;
                steer = Some((next_id, text));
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
    let state = response(wire, "state")?;
    let session = text_of(&state["sessionId"])?;
    orbist_trace::event!("driver.model", "harness": "pi", "session": session,
        "model": state["model"]["id"].as_str(), "provider": state["model"]["provider"].as_str());
    wire.send(&json!({ "id": "prompt", "type": "prompt", "message": text }))?;
    response(wire, "prompt")?;
    opening.started(&session);
    let mut reply = String::new();
    loop {
        let message = next(wire)?;
        if !message["type"].is_string()
            || message
                .get("aborted")
                .is_some_and(|flag| !flag.is_boolean())
        {
            return Err(DriveError::Protocol);
        }
        let update = &message["assistantMessageEvent"];
        if message["type"] == "message_update" && update["type"] == "text_delta" {
            reply.push_str(update["delta"].as_str().unwrap_or_default());
        } else if message["type"] == "message_update" && update["type"] == "error" {
            return Err(failure(Harness::Pi, &update["error"]));
        } else if message["type"] == "auto_retry_start"
            || (message["type"] == "agent_end" && message["willRetry"] == true)
        {
            return Err(failure(Harness::Pi, &message));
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
    orbist_trace::skip!("Reads wire messages from the harness driver; raw payloads are not traced");
    loop {
        let message = next(wire)?;
        if !message["type"].is_string() {
            return Err(DriveError::Protocol);
        }
        if message["type"] != "response" || message["id"] != id {
            continue;
        }
        let command = if id == "state" { "get_state" } else { "prompt" };
        if message.get("command").is_some_and(|name| name != command) {
            return Err(DriveError::Protocol);
        }
        return match message["success"].as_bool() {
            Some(true) => Ok(message["data"].clone()),
            Some(false) => Err(failure(Harness::Pi, &message["error"])),
            None => Err(DriveError::Protocol),
        };
    }
}

use super::limits::{Limits, Observation};
const GLANCE: Duration = Duration::from_millis(200);

const FRAME_LIMIT: u64 = 4 * 1024 * 1024;

pub(crate) struct Driver(pub(crate) Box<dyn ChildWrapper>);

impl Driver {
    pub(crate) fn spawn(command: Command) -> io::Result<Self> {
        orbist_trace::skip!("Process spawn wrapper; Process::spawn_checked records the launch");
        let mut command = CommandWrap::from(command);
        #[cfg(unix)]
        command.wrap(process_wrap::std::ProcessGroup::leader());
        #[cfg(windows)]
        command.wrap(process_wrap::std::JobObject);
        command.spawn().map(Self)
    }

    pub(crate) fn success(&mut self) -> io::Result<Option<bool>> {
        orbist_trace::skip!("Frequent non-blocking child exit poll");
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::process::{Pid, WaitId, WaitIdOptions as Options, waitid};
            let flags = Options::NOHANG | Options::EXITED | Options::NOWAIT;
            let pid = i32::try_from(self.0.id())
                .ok()
                .and_then(Pid::from_raw)
                .ok_or(io::ErrorKind::InvalidInput)?;
            Ok(waitid(WaitId::Pid(pid), flags)?.map(|status| status.exit_status() == Some(0)))
        }
        #[cfg(windows)]
        {
            Ok(self.0.try_wait()?.map(|status| status.success()))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        Ok(None)
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        orbist_trace::skip!("Drop-time child cleanup; the owner records why the driver ended");
        if self.0.kill().is_err() {
            drop(self.0.inner_mut().kill());
            drop(self.0.wait());
        }
    }
}

pub struct Process {
    started: Instant,
    progress: Instant,
    heard: Instant,
    limits: Limits,
    warning: Option<&'static str>,
    observer: Box<dyn Fn(Observation) + Send>,
    driver: Driver,
    input: SyncSender<Vec<u8>>,
    written: Receiver<io::Result<()>>,
    output: Receiver<io::Result<Vec<u8>>>,
    stop: Arc<AtomicBool>,
    checkout: Reservation,
}

fn read_frame(reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut frame = Vec::new();
    reader.take(FRAME_LIMIT + 1).read_until(b'\n', &mut frame)?;
    if frame.is_empty() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if frame.pop() != Some(b'\n') || frame.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(frame)
}

impl Process {
    pub fn spawn(
        launch: &NativeLaunch,
        programs: &Programs,
        directory: &Path,
        run: &str,
        stop: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        orbist_trace::skip!("Thin wrapper over spawn_checked, which records the launch");
        Self::spawn_checked(launch, programs, directory, run, stop, || Ok(()))
    }

    pub fn spawn_checked(
        launch: &NativeLaunch,
        programs: &Programs,
        directory: &Path,
        run: &str,
        stop: Arc<AtomicBool>,
        check: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<Self> {
        orbist_trace::event!("driver.launched", "run": run);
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
        check()?;
        let mut driver = Driver::spawn(command)?;
        let (Some(mut input), Some(output)) = (driver.0.stdin().take(), driver.0.stdout().take())
        else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let (messages, received) = sync_channel(8);
        thread::Builder::new().spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let frame = read_frame(&mut reader);
                let failed = frame.is_err();
                if messages.send(frame).is_err() || failed {
                    break;
                }
            }
        })?;
        let (send, frames) = sync_channel::<Vec<u8>>(1);
        let (ack, written) = sync_channel(1);
        thread::Builder::new().spawn(move || {
            for frame in frames {
                if ack.send(input.write_all(&frame)).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self {
            driver,
            started: Instant::now(),
            progress: Instant::now(),
            heard: Instant::now(),
            limits: Limits::default(),
            warning: None,
            observer: Box::new(|_| {}),
            input: send,
            written,
            output: received,
            stop,
            checkout,
        })
    }

    #[must_use]
    pub fn guard_degraded(&self) -> Option<&str> {
        orbist_trace::skip!("Read-only guard status accessor");
        self.checkout.degraded()
    }

    #[must_use]
    pub fn id(&self) -> u32 {
        orbist_trace::skip!("Read-only process id accessor");
        self.driver.0.id()
    }

    pub fn monitor(&mut self, limits: Limits, client: &dyn Client) {
        orbist_trace::skip!("Configure native driver before first message");
        self.limits = limits;
        self.observer = client.observer();
    }

    fn wait<T>(&mut self, channel: impl Fn(&Self) -> &Receiver<io::Result<T>>) -> io::Result<T> {
        loop {
            let expiry = |warning| {
                self.limits.expiry(
                    self.started.elapsed().as_secs(),
                    self.heard.elapsed().as_secs(),
                    self.progress.elapsed().as_secs(),
                    warning,
                )
            };
            let warning = expiry(true);
            if warning != self.warning {
                (self.observer)(Observation::Warning(warning));
                self.warning = warning;
            }
            if let Some(reason) = expiry(false) {
                orbist_trace::event!("driver.interrupted","reason":reason);
                return Err(io::Error::new(io::ErrorKind::TimedOut, reason));
            }
            if self.stop.load(Ordering::SeqCst) {
                orbist_trace::event!("driver.interrupted", "reason": "stopped");
                return Err(io::Error::other("stopped"));
            }
            match channel(self).recv_timeout(GLANCE) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) if self.driver.success()?.is_none() => {}
                _ => {
                    return channel(self)
                        .try_recv()
                        .unwrap_or_else(|_| Err(io::ErrorKind::UnexpectedEof.into()));
                }
            }
        }
    }
}

impl Wire for Process {
    fn send(&mut self, message: &Value) -> io::Result<()> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(io::Error::other("stopped"));
        }
        let mut frame = serde_json::to_vec(message)?;
        if frame.len() as u64 > FRAME_LIMIT {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        frame.push(b'\n');
        self.input
            .try_send(frame)
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.wait(|process| &process.written)
    }

    fn receive(&mut self) -> io::Result<Option<Value>> {
        let frame = match self.wait(|process| &process.output) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            result => result?,
        };
        let message: Value =
            serde_json::from_slice(&frame).map_err(|_| io::ErrorKind::InvalidData)?;
        if !message.is_object() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.heard = Instant::now();
        if progress_frame(&message) {
            self.progress = self.heard;
        }
        if message["subtype"] == "compact_boundary"
            || message["method"] == "thread/compacted"
            || message["params"]["item"]["type"] == "contextCompaction"
                && message["method"] == "item/completed"
        {
            (self.observer)(Observation::Compaction);
        }
        if let Some(input) = input_count(&message) {
            (self.observer)(Observation::Input(input));
            if self.limits.context.is_some_and(|cap| input >= cap) {
                orbist_trace::event!("driver.context_held","input":input);
                return Err(io::Error::other(format!(
                    "Context ceiling reached at {input} input tokens. Review before continuing."
                )));
            }
        }
        Ok(Some(message))
    }
}

fn progress_frame(message: &Value) -> bool {
    orbist_trace::skip!("Classify provider frames without logging contents");
    let method = message["method"].as_str();
    matches!(
        method,
        Some("tool/result" | "file/delta" | "checkpoint" | "item/fileChange/outputDelta")
    ) || method == Some("item/completed")
        && matches!(
            message["params"]["item"]["type"].as_str(),
            Some("commandExecution" | "fileChange" | "mcpToolCall" | "dynamicToolCall")
        )
        || matches!(
            message["type"].as_str(),
            Some("tool_result" | "file_delta" | "checkpoint" | "tool_execution_end")
        )
        || message["message"]["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part["type"] == "tool_result"))
        || message["params"]["update"]["status"] == "completed"
            && message["params"]["update"]["sessionUpdate"] == "tool_call_update"
}

fn input_count(message: &Value) -> Option<u64> {
    orbist_trace::skip!("Extract input counters without logging provider frames");
    let usage = message
        .pointer("/message/usage")
        .or_else(|| message.pointer("/result/usage"))
        .unwrap_or(&message["usage"]);
    message
        .pointer("/params/tokenUsage/last/inputTokens")
        .and_then(Value::as_u64)
        .or_else(|| usage["inputTokens"].as_u64())
        .or_else(|| {
            usage["input_tokens"].as_u64().map(|input| {
                input
                    .saturating_add(
                        usage["cache_read_input_tokens"]
                            .as_u64()
                            .unwrap_or_default(),
                    )
                    .saturating_add(
                        usage["cache_creation_input_tokens"]
                            .as_u64()
                            .unwrap_or_default(),
                    )
            })
        })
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
    orbist_trace::skip!("Pure prompt assembly from skill descriptions; prompt text is not traced");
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
    orbist_trace::skip!("Pure hook configuration builder; binary paths are not traced");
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
    orbist_trace::skip!("Pure hook configuration builder; binary paths are not traced");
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
                failure(harness, &reply["error"]),
                DriveError::Refused(_)
            ));
        }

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

#[cfg(test)]
mod limits_tests {
    use super::*;
    #[test]
    fn heartbeat_stalls() {
        let policy = Limits {
            no_progress: 10,
            ..Limits::default()
        };
        for elapsed in 1..=10 {
            assert!(!progress_frame(&serde_json::json!({"type":"heartbeat"})));
            assert_eq!(
                policy.expiry(elapsed, 0, elapsed, false).is_some(),
                elapsed >= 10
            );
            assert_eq!(
                policy.expiry(elapsed, 0, elapsed, true).is_some(),
                elapsed >= 8
            );
        }
        assert!(progress_frame(&serde_json::json!({"type":"tool_result"})));
        assert_eq!(policy.expiry(10, 0, 0, false), None);
        assert_eq!(
            policy.expiry(7200, 0, 0, false),
            Some("TimedOut: wall clock")
        );
        assert_eq!(policy.expiry(600, 600, 0, false), Some("TimedOut: silence"));
        assert_eq!(
            input_count(
                &serde_json::json!({"usage":{"input_tokens":10,"cache_read_input_tokens":9}})
            ),
            Some(19)
        );
    }
}
