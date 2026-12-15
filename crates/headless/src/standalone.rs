use std::{
    env,
    ffi::OsString,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc,
    time::Duration,
};

use orbist_protocol::{LocalReply, LocalRequest};
use orbist_system1::{HookEvent, HookResult};
use serde_json::{Value, json};

const MAX_FRAME: u64 = 1 << 20;

fn decode(harness: &str, event: &str, input: &[u8]) -> Option<HookEvent> {
    let raw: Value = serde_json::from_slice(input).ok()?;
    let object = raw.as_object()?;
    if object
        .get("hook_event_name")
        .is_some_and(|name| name != event)
        || ["project", "machine", "managed", "task", "project_id"]
            .iter()
            .any(|key| object.contains_key(*key))
    {
        return None;
    }
    let session = raw["session_id"].as_str()?;
    if env::var("ORBIST_SYSTEM1_SESSION").is_ok_and(|id| id != session) {
        return None;
    }
    let cwd = env::current_dir().ok()?.canonicalize().ok()?;
    if cwd != Path::new(raw["cwd"].as_str()?).canonicalize().ok()? {
        return None;
    }
    let (operation, mut payload) = match (harness, event) {
        ("claude" | "codex", "UserPromptSubmit") => {
            let operation = match raw.get("turn_id") {
                Some(id) => id.as_str()?,
                None => "unidentified",
            };
            (operation, json!({"prompt":raw["prompt"].as_str()?}))
        }
        ("claude", "PostToolUse") => {
            if let Some(version) = raw
                .get("claude_code_version")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| env::var("CLAUDE_CODE_VERSION").ok())
            {
                let release =
                    orbist_engine::execution::release_version(version.split_whitespace().next()?)?;
                if (release.major, release.minor, release.patch) < (2, 1, 121) {
                    return None;
                }
            }
            let response = raw.get("tool_response")?;
            if !(response.is_string()
                || raw["tool_name"] == "Bash"
                    && response["stdout"].is_string()
                    && response["stderr"].is_string()
                    && response["isImage"] != true
                    && response["interrupted"] != true)
            {
                return None;
            }
            (
                raw["tool_use_id"].as_str()?,
                json!({"tool_response":response}),
            )
        }
        ("opencode", "execute.after")
            if raw.get("error").is_none() && raw.get("status").is_none_or(|s| s == "completed") =>
        {
            (
                raw["call_id"].as_str()?,
                json!({"result":raw["result"].as_str()?}),
            )
        }
        _ => return None,
    };
    if let Some(turn) = raw.get("turn_id") {
        payload["turn_id"] = Value::String(turn.as_str()?.into());
    }
    if let Ok(task) = env::var("ORBIST_SYSTEM1_TASK") {
        payload["managed_task"] = Value::String(task);
    }
    Some(HookEvent {
        harness: harness.into(),
        event: event.into(),
        session: session.into(),
        operation: operation.into(),
        cwd: cwd.to_str()?.into(),
        payload,
    })
}

fn encode(event: &HookEvent, result: HookResult) -> Option<Value> {
    let output = match (event.harness.as_str(), event.event.as_str(), result) {
        ("claude" | "codex", "UserPromptSubmit", HookResult::Append(text)) if !text.is_empty() => {
            json!({"hookEventName":event.event,"additionalContext":text})
        }
        ("claude", "PostToolUse", HookResult::Replace(value))
            if value.is_string() == event.payload["tool_response"].is_string()
                && (value.is_string()
                    || value["stdout"].is_string() && value["stderr"].is_string()) =>
        {
            json!({"hookEventName":event.event,"updatedToolOutput":value})
        }
        ("opencode", "execute.after", HookResult::Replace(value)) if value.is_string() => {
            return Some(json!({"result":value}));
        }
        _ => return None,
    };
    Some(json!({"hookSpecificOutput":output}))
}

fn call(state: &Path, event: HookEvent) -> Option<LocalReply> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?
        .block_on(async {
            tokio::time::timeout(
                Duration::from_millis(750),
                crate::local::call(state, &LocalRequest::System1Hook { event }),
            )
            .await
            .ok()?
            .ok()
        })
}

fn hook(state: &Path, args: &[OsString]) -> Option<()> {
    let [h, e] = args else { return None };
    let mut bytes = Vec::new();
    io::stdin()
        .take(MAX_FRAME + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_FRAME {
        return None;
    }
    let mut event = decode(h.to_str()?, e.to_str()?, &bytes)?;
    let LocalReply::System1Hook(result) = call(state, event.clone())? else {
        return None;
    };
    let delivered = crate::system1::delivery_key(&event, &result)?;
    let output = encode(&event, result)?;
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{output}").ok()?;
    stdout.flush().ok()?;
    drop(stdout);
    event.event = "delivered".into();
    event.payload = Value::String(delivered);
    call(state, event)?;
    Some(())
}

pub fn dispatch(arguments: &[OsString], folder: Option<PathBuf>) -> Option<ExitCode> {
    let [_, command, rest @ ..] = arguments else {
        return None;
    };
    let command = command.to_str()?;
    if !matches!(command, "hook" | "mcp-proxy") {
        return None;
    }
    let directory = env::var_os("ORBIST_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| folder.filter(|p| p.join("local.sock").exists()))
        .or_else(|| crate::state::directory(None, "coordinator").ok());
    if command == "hook" {
        if let Some(state) = directory {
            let args = rest.to_vec();
            let (send, receive) = mpsc::channel();
            if std::thread::Builder::new()
                .spawn(move || {
                    let _sent = send.send(hook(&state, &args));
                })
                .is_ok()
            {
                let _completed = receive.recv_timeout(Duration::from_millis(1800));
            }
        }
        return Some(ExitCode::SUCCESS);
    }
    let [separator, argv @ ..] = rest else {
        return Some(ExitCode::FAILURE);
    };
    if separator != "--" || argv.is_empty() {
        return Some(ExitCode::FAILURE);
    }
    Some(
        directory
            .and_then(|state| run_proxy(&state, argv))
            .unwrap_or(ExitCode::FAILURE),
    )
}

fn fingerprint(argv: &[OsString]) -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(argv).ok()?);
    let path = Path::new(argv.first()?);
    if !path.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut buffer = [0; 8192];
    loop {
        let count = file.read(&mut buffer).ok()?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    let mut digest = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(&mut digest, "{byte:02x}").ok()?;
    }
    Some(digest)
}

fn run_proxy(state: &Path, argv: &[OsString]) -> Option<ExitCode> {
    let mut argv = argv.to_vec();
    let program = Path::new(argv.first()?);
    let path = if program.components().count() == 1 {
        orbist_engine::execution::Programs::installed().resolve(program.to_str()?)?
    } else {
        program.to_owned()
    }
    .canonicalize()
    .ok()?;
    argv[0] = path.clone().into_os_string();
    let managed = path == env::current_exe().ok()?.canonicalize().ok()?;
    let mut session = [0u8; 24];
    getrandom::fill(&mut session).ok()?;
    let mut event = HookEvent {
        harness: "mcp".into(),
        event: "launch".into(),
        session: format!("{session:x?}"),
        operation: "launch".into(),
        cwd: env::current_dir()
            .ok()?
            .canonicalize()
            .ok()?
            .to_str()?
            .into(),
        payload: if managed {
            json!({"argv":argv.iter().map(|v|v.to_str()).collect::<Option<Vec<_>>>()?})
        } else {
            json!({"server":path,"digest":fingerprint(&argv)?})
        },
    };
    let state = if managed {
        Path::new(argv.windows(2).find(|v| v[0] == "--state")?.get(1)?)
    } else {
        state
    };
    if call(state, event.clone())? != LocalReply::Done {
        return None;
    }
    if !managed && event.payload["digest"] != fingerprint(&argv)? {
        return None;
    }
    event.payload = Value::Null;
    event.event = "policy".into();
    let ask = |event| {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                tokio::time::timeout(
                    Duration::from_millis(500),
                    crate::local::call(state, &LocalRequest::System1Hook { event }),
                )
                .await
                .ok()?
                .ok()
            })
        })
    };
    let policy = || {
        let LocalReply::Output(policy) = ask(event.clone())? else {
            return None;
        };
        serde_json::from_value(policy).ok()
    };
    let delivered = |id: &str, savings: orbist_system1::Savings| {
        let mut ack = event.clone();
        ack.event = "delivered".into();
        ack.operation = orbist_engine::work::spec_digest(id);
        ack.payload = json!(savings);
        drop(ask(ack));
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .ok()?;
    let code = runtime
        .block_on(crate::proxy::relay(&argv, policy, delivered))
        .ok()?;
    runtime.shutdown_background();
    Some(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}
