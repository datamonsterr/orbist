use std::{
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::Stdio,
    str::FromStr,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{
    Harness, Model, NativeLaunch, Programs, QuotaReader, Reading, Sample, native::Driver,
    native_launch,
};

const READ_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_STEP: Duration = Duration::from_millis(20);
const MAX_OUTPUT_BYTES: u64 = 256 * 1024;
const FIVE_HOURS_MS: u64 = 5 * 3_600_000;
const SEVEN_DAYS_MS: u64 = 7 * 86_400_000;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HarnessSnapshot {
    pub reading: Option<Reading>,
    pub models: Vec<Model>,
}

pub trait QuotaTransport: Send + Sync {
    fn read_snapshot(
        &self,
        harness: Harness,
        account: &str,
        include_models: bool,
    ) -> Result<HarnessSnapshot, String>;
}

#[derive(Debug, Clone)]
pub struct HarnessQuotaTransport {
    data: PathBuf,
    programs: Programs,
}

impl HarnessQuotaTransport {
    #[must_use]
    pub fn new(data: PathBuf, programs: Programs) -> Self {
        orbist_trace::skip!("Pure constructor for harness quota transport");
        Self { data, programs }
    }
}

impl QuotaTransport for HarnessQuotaTransport {
    fn read_snapshot(
        &self,
        harness: Harness,
        account: &str,
        include_models: bool,
    ) -> Result<HarnessSnapshot, String> {
        orbist_trace::skip!(
            "Delegates to HarnessQuotaReader::read_snapshot which traces completion"
        );
        HarnessQuotaReader::new(harness, self.data.clone(), self.programs.clone())
            .read_snapshot(account, include_models)
    }
}

#[derive(Debug, Clone)]
pub struct HarnessQuotaReader {
    harness: Harness,
    data: PathBuf,
    programs: Programs,
    timeout: Duration,
}

impl HarnessQuotaReader {
    #[must_use]
    pub fn new(harness: Harness, data: PathBuf, programs: Programs) -> Self {
        orbist_trace::skip!("Pure constructor for harness quota reader");
        Self {
            harness,
            data,
            programs,
            timeout: READ_TIMEOUT,
        }
    }

    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        orbist_trace::skip!("Pure timeout builder for harness quota reader");
        self.timeout = timeout;
        self
    }

    pub fn read_snapshot(
        &self,
        account: &str,
        include_models: bool,
    ) -> Result<HarnessSnapshot, String> {
        if account.is_empty()
            || account.contains(['/', '\\'])
            || matches!(account, "." | "..")
            || std::path::Path::new(account)
                .file_name()
                .is_none_or(|name| name != account)
        {
            return Err("Invalid account directory".into());
        }
        let masked = orbist_protocol::account::mask_account(account);
        let outcome = match self.harness {
            Harness::Codex => self.read_codex(account, include_models),
            Harness::Antigravity => self.read_antigravity(account, include_models),
            Harness::Claude => self.read_claude(account, include_models),
            Harness::Cursor | Harness::Grok | Harness::Pi => Ok(HarnessSnapshot::default()),
        };
        orbist_trace::event!(
            "quota.reader_finished",
            "harness": self.harness,
            "account": masked,
            "ok": outcome.is_ok(),
            "has_reading": outcome.as_ref().is_ok_and(|s| s.reading.is_some()),
            "models": outcome.as_ref().map_or(0, |s| s.models.len()),
        );
        outcome
    }

    fn login_root(&self, account: &str) -> PathBuf {
        orbist_trace::skip!("Private account directory path stays out of the trace");
        self.data.join("logins").join(account)
    }

    fn read_codex(&self, account: &str, include_models: bool) -> Result<HarnessSnapshot, String> {
        orbist_trace::skip!("read_snapshot records the harness read outcome without raw payloads");
        let launch = if account == "system-codex" {
            NativeLaunch::system(Harness::Codex)
        } else {
            native_launch(Harness::Codex, &self.login_root(account))
        }
        .ok_or_else(|| "codex launch unavailable".to_owned())?;
        let mut session = RpcSession::spawn(&launch, &self.programs, self.timeout)?;
        session.send(&json!({
            "id": 1,
            "method": "initialize",
            "params": { "clientInfo": { "name": "orbist", "version": env!("CARGO_PKG_VERSION") } },
        }))?;
        session.answer(1)?;
        session.send(&json!({ "method": "initialized" }))?;
        session.send(&json!({
            "id": 2,
            "method": "account/rateLimits/read",
            "params": {},
        }))?;
        let limits = session.answer(2)?;
        let reading = parse_codex_rate_limits(&limits);
        let models = if include_models {
            session.send(&json!({
                "id": 3,
                "method": "model/list",
                "params": {},
            }))?;
            session
                .answer(3)
                .map_or_else(|_| Vec::new(), |result| parse_models_list(&result))
        } else {
            Vec::new()
        };
        Ok(HarnessSnapshot { reading, models })
    }

    fn read_antigravity(
        &self,
        account: &str,
        include_models: bool,
    ) -> Result<HarnessSnapshot, String> {
        orbist_trace::skip!("read_snapshot records the harness read outcome without raw payloads");
        let root = self.login_root(account);
        let launch = native_launch(Harness::Antigravity, &root)
            .ok_or_else(|| "antigravity launch unavailable".to_owned())?;
        let mut session = RpcSession::spawn(&launch, &self.programs, self.timeout)?;
        session.send(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": { "name": "orbist", "version": env!("CARGO_PKG_VERSION") }
            }
        }))?;
        let initialized = session.answer(1)?;
        session.send(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "session/new",
            "params": {
                "cwd": root,
                "mcpServers": [],
            }
        }))?;
        let started = session.answer(2)?;
        let reading =
            parse_antigravity_quota(&started).or_else(|| parse_antigravity_quota(&initialized));
        let models = if include_models {
            parse_models_list(&started)
        } else {
            Vec::new()
        };
        Ok(HarnessSnapshot { reading, models })
    }

    fn read_claude(&self, account: &str, include_models: bool) -> Result<HarnessSnapshot, String> {
        orbist_trace::skip!("read_snapshot records the harness read outcome without raw payloads");
        let root = self.login_root(account);
        let launch = if account == "system-claude" {
            NativeLaunch::vendor_cli(
                "claude",
                ["auth", "status", "--json"].map(str::to_owned).to_vec(),
                Vec::new(),
                None,
            )
        } else {
            NativeLaunch::vendor_cli(
                "claude",
                ["auth", "status", "--json"].map(str::to_owned).to_vec(),
                vec![("CLAUDE_CONFIG_DIR", root.display().to_string())],
                Some(&root),
            )
        };
        let output = run_json_command(&launch, &self.programs, self.timeout)?;
        if output.get("loggedIn").and_then(Value::as_bool) == Some(false) {
            return Err("claude account is not signed in".to_owned());
        }
        let mut reading = parse_claude_quota(&output);
        if reading.is_none() && account != "system-claude" {
            let credentials = root.join(".credentials.json");
            if credentials.is_file() {
                reading = claude_usage(&credentials, self.timeout)?;
            }
        }
        let models = if include_models {
            parse_models_list(&output)
        } else {
            Vec::new()
        };
        Ok(HarnessSnapshot { reading, models })
    }
}

fn claude_usage(file: &std::path::Path, timeout: Duration) -> Result<Option<Reading>, String> {
    orbist_trace::skip!("OAuth credentials and provider responses must stay out of recordings");
    let credentials: Value = serde_json::from_reader(
        std::fs::File::open(file)
            .map_err(|_| "Cannot read Claude credentials")?
            .take(MAX_OUTPUT_BYTES),
    )
    .map_err(|_| "Invalid Claude credentials")?;
    let Some(token) = credentials
        .pointer("/claudeAiOauth/accessToken")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(timeout))
        .build()
        .into();
    let response = agent
        .get("https://api.anthropic.com/api/oauth/usage")
        .header("Authorization", format!("Bearer {token}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .call()
        .map_err(|_| "Claude usage unavailable")?;
    let payload: Value =
        serde_json::from_reader(response.into_body().into_reader().take(MAX_OUTPUT_BYTES))
            .map_err(|_| "Invalid Claude usage response")?;
    Ok(parse_claude_quota(&payload))
}

impl QuotaReader for HarnessQuotaReader {
    fn read(&self, account: &str) -> Option<Sample> {
        orbist_trace::skip!("read_snapshot records the harness read outcome");
        self.read_snapshot(account, false)
            .ok()
            .and_then(|snapshot| snapshot.reading)
            .map(|reading| Sample {
                window: reading.window,
                remaining: reading.remaining,
            })
    }
}

struct RpcSession {
    _driver: Driver,
    stdin: Box<dyn Write + Send>,
    lines: mpsc::Receiver<String>,
    deadline: Instant,
}

impl RpcSession {
    fn spawn(
        launch: &NativeLaunch,
        programs: &Programs,
        timeout: Duration,
    ) -> Result<Self, String> {
        orbist_trace::skip!("Bounded RPC subprocess spawn; read_snapshot records the outcome");
        let mut command = launch
            .command(programs)
            .map_err(|error| error.to_string())?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut driver = Driver::spawn(command).map_err(|error| error.to_string())?;
        let stdin = driver
            .0
            .stdin()
            .take()
            .ok_or_else(|| "missing stdin".to_owned())?;
        let stdout = driver
            .0
            .stdout()
            .take()
            .ok_or_else(|| "missing stdout".to_owned())?;
        let (tx, rx) = mpsc::sync_channel(64);
        thread::Builder::new()
            .spawn(move || {
                let mut reader = BufReader::new(stdout.take(MAX_OUTPUT_BYTES));
                let mut line = String::new();
                while let Ok(read) = reader.read_line(&mut line) {
                    if read == 0 {
                        break;
                    }
                    let sent = tx.send(std::mem::take(&mut line)).is_ok();
                    if !sent {
                        break;
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            _driver: driver,
            stdin: Box::new(stdin),
            lines: rx,
            deadline: Instant::now() + timeout,
        })
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        orbist_trace::skip!("Writes a JSON-RPC request frame without tracing raw wire data");
        let encoded = serde_json::to_string(message).map_err(|error| error.to_string())?;
        self.stdin
            .write_all(encoded.as_bytes())
            .and_then(|()| self.stdin.write_all(b"\n"))
            .and_then(|()| self.stdin.flush())
            .map_err(|error| error.to_string())
    }

    fn answer(&self, id: u64) -> Result<Value, String> {
        orbist_trace::skip!("Reads JSON-RPC response frames within the deadline");
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("quota reader timed out".to_owned());
            }
            let line = self
                .lines
                .recv_timeout(remaining)
                .map_err(|_| "quota reader closed or timed out".to_owned())?;
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if message.get("error").is_some() {
                return Err("harness returned an error".to_owned());
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

fn run_json_command(
    launch: &NativeLaunch,
    programs: &Programs,
    timeout: Duration,
) -> Result<Value, String> {
    orbist_trace::skip!("Bounded one-shot JSON CLI invocation; read_snapshot records the outcome");
    let mut command = launch
        .command(programs)
        .map_err(|error| error.to_string())?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut driver = Driver::spawn(command).map_err(|error| error.to_string())?;
    let stdout = driver
        .0
        .stdout()
        .take()
        .ok_or_else(|| "missing stdout".to_owned())?;
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            let mut buffer = String::new();
            if let Ok(size) = stdout
                .take(MAX_OUTPUT_BYTES + 1)
                .read_to_string(&mut buffer)
                && size as u64 <= MAX_OUTPUT_BYTES
            {
                drop(tx.send(buffer));
            }
        })
        .map_err(|error| error.to_string())?;
    let deadline = Instant::now() + timeout;
    loop {
        match driver.success().map_err(|error| error.to_string())? {
            Some(true) => break,
            Some(false) => return Err("command exited with failure".to_owned()),
            None if Instant::now() < deadline => thread::sleep(POLL_STEP),
            None => return Err("command timed out".to_owned()),
        }
    }
    drop(driver);
    let raw = rx
        .recv_timeout(POLL_STEP * 10)
        .map_err(|_| "missing command output".to_owned())?;
    serde_json::from_str(&raw).map_err(|error| error.to_string())
}

fn parse_resets_at_ms(value: &Value) -> Option<u64> {
    orbist_trace::skip!("Pure timestamp parser for harness quota responses");
    let field = value.get("resetsAt").or_else(|| value.get("resets_at"))?;
    if let Some(number) = field.as_u64() {
        return Some(if number < 10_000_000_000 {
            number.saturating_mul(1_000)
        } else {
            number
        });
    }
    let text = field.as_str()?;
    let timestamp = jiff::Timestamp::from_str(text).ok()?;
    u64::try_from(timestamp.as_millisecond()).ok()
}

fn parse_window_ms(value: &Value) -> Option<u64> {
    orbist_trace::skip!("Pure window duration parser for harness quota responses");
    if let Some(ms) = value
        .get("window_ms")
        .or_else(|| value.get("windowMs"))
        .and_then(Value::as_u64)
    {
        return Some(ms);
    }
    if let Some(mins) = value
        .get("windowDurationMins")
        .or_else(|| value.get("window_duration_mins"))
        .and_then(Value::as_u64)
    {
        return Some(mins.saturating_mul(60_000));
    }
    value
        .get("limitWindowSeconds")
        .or_else(|| value.get("windowSeconds"))
        .or_else(|| value.get("window_seconds"))
        .and_then(Value::as_u64)
        .map(|secs| secs.saturating_mul(1_000))
}

fn percent_to_u64(value: &Value) -> Option<u64> {
    orbist_trace::skip!("Pure percentage normalizer for harness quota responses");
    if let Some(whole) = value.as_u64() {
        return (whole <= 100).then_some(whole);
    }
    let float = value.as_f64()?;
    if !(0.0..=100.0).contains(&float) {
        return None;
    }
    let clamped = float.round();
    format!("{clamped:.0}").parse::<u64>().ok()
}

fn window_id(resets_at: Option<u64>, explicit: Option<u64>) -> u64 {
    orbist_trace::skip!("Pure monotonic window key derivation");
    if let Some(window) = explicit {
        return window;
    }
    resets_at.map_or(1, |ms| (ms / 60_000).max(1))
}

fn parse_quota_window(window: &Value, default_window_ms: Option<u64>) -> Option<Reading> {
    orbist_trace::skip!("Pure parser for a single quota window payload");
    let object = window.as_object()?;
    let resets_at = parse_resets_at_ms(window);
    let window_ms = parse_window_ms(window).or(default_window_ms);
    let explicit_window = object.get("window").and_then(Value::as_u64);
    if let Some(remaining) = object.get("remaining").and_then(Value::as_u64) {
        return Some(Reading {
            window: window_id(resets_at, explicit_window),
            remaining,
            percentage: false,
            limit: object.get("limit").and_then(Value::as_u64),
            resets_at,
            window_ms,
        });
    }
    if let Some(used) = object
        .get("usedPercent")
        .or_else(|| object.get("used_percent"))
        .or_else(|| object.get("utilization"))
        .and_then(percent_to_u64)
    {
        return Some(Reading {
            window: window_id(resets_at, explicit_window),
            remaining: 100_u64.saturating_sub(used),
            percentage: true,
            limit: Some(100),
            resets_at,
            window_ms,
        });
    }
    let remaining = object
        .get("remainingPercent")
        .or_else(|| object.get("remaining_percent"))
        .and_then(percent_to_u64)?;
    Some(Reading {
        window: window_id(resets_at, explicit_window),
        remaining,
        percentage: true,
        limit: Some(100),
        resets_at,
        window_ms,
    })
}

fn parse_codex_rate_limits(result: &Value) -> Option<Reading> {
    orbist_trace::skip!("Pure parser for Codex rateLimits payload");
    let limits = result
        .get("rateLimits")
        .or_else(|| result.get("rateLimitsByLimitId")?.get("codex"))
        .unwrap_or(result);
    for candidate in [
        limits.get("primary"),
        limits.get("secondary"),
        limits.get("individualLimit"),
        Some(limits),
    ] {
        if let Some(reading) = candidate.and_then(|node| parse_quota_window(node, None)) {
            return Some(reading);
        }
    }
    None
}

fn parse_antigravity_quota(result: &Value) -> Option<Reading> {
    orbist_trace::skip!("Pure parser for Antigravity ACP quota metadata");
    for candidate in [
        result
            .get("_meta")
            .and_then(|meta| meta.get("antigravity"))
            .and_then(|agy| agy.get("quota")),
        result.get("quota"),
        result.get("rateLimits"),
    ] {
        if let Some(reading) = candidate.and_then(|node| parse_quota_window(node, None)) {
            return Some(reading);
        }
    }
    None
}

fn parse_claude_quota(value: &Value) -> Option<Reading> {
    orbist_trace::skip!("Pure parser for Claude quota payload");
    for (candidate, default_ms) in [
        (value.get("quota"), None),
        (value.get("rateLimits"), None),
        (value.get("usage"), None),
        (value.get("five_hour"), Some(FIVE_HOURS_MS)),
        (value.get("seven_day"), Some(SEVEN_DAYS_MS)),
    ] {
        if let Some(node) = candidate {
            if let Some(reading) = parse_quota_window(node, default_ms) {
                return Some(reading);
            }
            if let Some(reading) = node
                .get("five_hour")
                .and_then(|inner| parse_quota_window(inner, Some(FIVE_HOURS_MS)))
                .or_else(|| {
                    node.get("seven_day")
                        .and_then(|inner| parse_quota_window(inner, Some(SEVEN_DAYS_MS)))
                })
                .or_else(|| {
                    node.get("primary")
                        .and_then(|inner| parse_quota_window(inner, None))
                })
            {
                return Some(reading);
            }
        }
    }
    None
}

fn parse_models_list(value: &Value) -> Vec<Model> {
    orbist_trace::skip!("Pure parser for harness model list payloads");
    let array = value
        .as_array()
        .or_else(|| value.get("data").and_then(Value::as_array))
        .or_else(|| {
            value
                .get("models")
                .and_then(|models| models.get("availableModels"))
                .and_then(Value::as_array)
        })
        .or_else(|| value.get("availableModels").and_then(Value::as_array))
        .or_else(|| value.get("models").and_then(Value::as_array));
    let mut models = Vec::new();
    if let Some(entries) = array {
        for entry in entries {
            let name = entry
                .as_str()
                .or_else(|| entry.get("modelId").and_then(Value::as_str))
                .or_else(|| entry.get("id").and_then(Value::as_str))
                .or_else(|| entry.get("model").and_then(Value::as_str))
                .or_else(|| entry.get("name").and_then(Value::as_str));
            if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
                let model = Model {
                    name: name.to_owned(),
                    reasoning: None,
                    speed: None,
                };
                if !models.contains(&model) {
                    models.push(model);
                }
            }
        }
    }
    if models.is_empty()
        && let Some(current) = value
            .get("models")
            .and_then(|models| models.get("currentModelId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
    {
        models.push(Model {
            name: current.to_owned(),
            reasoning: None,
            speed: None,
        });
    }
    models
}
