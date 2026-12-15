use std::{
    collections::HashSet,
    ffi::OsString,
    io::{BufRead, Read},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use orbist_system1::{PrunePolicy, Tool, prune, relevance};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    sync::{Mutex, mpsc},
    time::timeout,
};

const LIMIT: u64 = 8 << 20;
const GRACE: Duration = Duration::from_secs(5);

fn parse(line: &str) -> Result<Value> {
    ensure!(
        line.ends_with('\n') && line.len() as u64 <= LIMIT,
        "invalid MCP frame"
    );
    let msg: Value = serde_json::from_str(line).map_err(|_| anyhow::anyhow!("invalid MCP JSON"))?;
    let id = msg.get("id");
    let method = msg.get("method");
    let result = msg.get("result");
    let error = msg.get("error");
    ensure!(
        msg["jsonrpc"] == "2.0"
            && id.is_none_or(|v| v.is_string() || v.is_i64() || v.is_u64())
            && if let Some(method) = method {
                method.is_string() && result.is_none() && error.is_none()
            } else if let Some(error) = error {
                result.is_none()
                    && error["message"].is_string()
                    && (error["code"].is_i64() || error["code"].is_u64())
            } else {
                id.is_some() && result.is_some_and(Value::is_object)
            },
        "invalid MCP envelope"
    );
    Ok(msg)
}

const CONTEXT: usize = 4096;

#[derive(Default)]
struct Session {
    lists: HashSet<String>,
    calls: HashSet<String>,
    called: HashSet<String>,
    context: String,
    disabled: bool,
}

enum Reply {
    List {
        id: String,
        called: Vec<String>,
        context: String,
    },
    Call {
        id: String,
    },
}

fn leaves(value: &Value, out: &mut String) {
    match value {
        Value::String(text) => {
            out.push(' ');
            out.push_str(text);
        }
        Value::Array(items) => items.iter().for_each(|v| leaves(v, out)),
        Value::Object(map) => map.values().for_each(|v| leaves(v, out)),
        _ => {}
    }
}

impl Session {
    fn request(&mut self, msg: &Value) {
        if self.disabled {
            return;
        }
        let (set, key) = match msg["method"].as_str() {
            Some("tools/list") if !msg["id"].is_null() => (&mut self.lists, msg["id"].to_string()),
            Some("tools/call") => {
                let Some(name) = msg["params"]["name"].as_str() else {
                    return;
                };
                if !msg["id"].is_null() && self.calls.len() < 4096 {
                    self.calls.insert(msg["id"].to_string());
                }
                let mut text = String::from(name);
                leaves(&msg["params"]["arguments"], &mut text);
                let room = CONTEXT.saturating_sub(self.context.len());
                let end = (0..=room.min(text.len()))
                    .rev()
                    .find(|&i| text.is_char_boundary(i))
                    .unwrap_or(0);
                self.context.push(' ');
                self.context.push_str(&text[..end]);
                (&mut self.called, name.to_owned())
            }
            _ => return,
        };
        if key.len() > 1024 || set.len() >= 4096 {
            self.disabled = true;
            self.lists.clear();
        } else {
            set.insert(key);
        }
    }

    fn response(&mut self, msg: &Value) -> Option<Reply> {
        if msg["method"] == "notifications/tools/list_changed" {
            self.lists.clear();
        }
        if msg.get("method").is_some() {
            return None;
        }
        let id = msg["id"].to_string();
        if self.lists.remove(&id) && msg["result"]["tools"].is_array() {
            return Some(Reply::List {
                id,
                called: self.called.iter().cloned().collect(),
                context: self.context.clone(),
            });
        }
        (self.calls.remove(&id) && msg["result"]["content"].is_array())
            .then_some(Reply::Call { id })
    }
}

#[derive(Deserialize)]
struct Page<'a> {
    #[serde(borrow)]
    result: Definitions<'a>,
}

#[derive(Deserialize)]
struct Definitions<'a> {
    #[serde(borrow)]
    tools: &'a RawValue,
}

pub(crate) fn reduce(
    line: &str,
    msg: &Value,
    policy: &PrunePolicy,
    context: &str,
) -> Option<String> {
    let page: Page = serde_json::from_str(line).ok()?;
    let array = page.result.tools.get();
    let raw: Vec<&RawValue> = serde_json::from_str(array).ok()?;
    let tools = msg["result"]["tools"]
        .as_array()?
        .iter()
        .zip(&raw)
        .map(|(tool, bytes)| {
            let name = tool["name"].as_str()?;
            Some(Tool {
                name: name.to_owned(),
                schema_bytes: bytes.get().len().try_into().ok()?,
                relevance: relevance(
                    context,
                    name,
                    tool["description"].as_str().unwrap_or_default(),
                ),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let selected = prune(&tools, policy);
    if selected.len() == raw.len() {
        return None;
    }
    let start = array.as_ptr().addr() - line.as_ptr().addr();
    let mut out = line[..=start].to_owned();
    for (position, index) in selected.into_iter().enumerate() {
        if position > 0 {
            out.push(',');
        }
        out.push_str(raw[index].get());
    }
    out.push_str(&line[start + array.len() - 1..]);
    Some(out)
}

async fn requests(mut stdin: ChildStdin, session: &Mutex<Session>) -> Result<()> {
    let (tx, mut rx) = mpsc::channel(1);
    std::thread::Builder::new().spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            let mut line = String::new();
            let read = input.by_ref().take(LIMIT + 1).read_line(&mut line);
            if matches!(read, Ok(0)) {
                break;
            }
            let stop = read.is_err() || !line.ends_with('\n');
            if tx.blocking_send(read.map(|_| line)).is_err() || stop {
                break;
            }
        }
    })?;
    while let Some(line) = rx.recv().await {
        let line = line?;
        session.lock().await.request(&parse(&line)?);
        stdin.write_all(line.as_bytes()).await?;
    }
    Ok(())
}

pub struct Delivery<'a> {
    pub id: &'a str,
    pub original: &'a str,
    pub called: &'a [String],
    pub context: &'a str,
}

fn compact_call(
    msg: &Value,
    id: &str,
    results: &mut impl FnMut(&str, &str) -> Option<String>,
) -> Option<String> {
    let result = msg["result"].as_object()?;
    if result.get("isError").is_some_and(|e| e != false) || result.contains_key("structuredContent")
    {
        return None;
    }
    let mut out = msg.clone();
    let mut changed = false;
    for (index, item) in out["result"]["content"]
        .as_array_mut()?
        .iter_mut()
        .enumerate()
    {
        if item["type"] != "text" {
            continue;
        }
        let Some(text) = item["text"].as_str() else {
            continue;
        };
        if let Some(reduced) = results(&format!("{id}/{index}"), text) {
            item["text"] = Value::String(reduced);
            changed = true;
        }
    }
    changed.then(|| format!("{out}\n"))
}

async fn responses(
    stdout: ChildStdout,
    session: &Mutex<Session>,
    mut policy: impl FnMut() -> Option<PrunePolicy>,
    mut results: impl FnMut(&str, &str) -> Option<String>,
    mut delivered: impl FnMut(&Delivery<'_>),
) -> Result<()> {
    let mut input = BufReader::new(stdout);
    let mut output = tokio::io::stdout();
    loop {
        let mut line = String::new();
        if (&mut input).take(LIMIT + 1).read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let msg = parse(&line)?;
        let reply = session.lock().await.response(&msg);
        let mut listed = None;
        let mut replacement = None;
        match reply {
            Some(Reply::List {
                id,
                mut called,
                context,
            }) => {
                if let Some(mut p) = policy() {
                    called.append(&mut p.called);
                    p.called = called.clone();
                    replacement = reduce(&line, &msg, &p, &context);
                    listed = Some((id, called, context));
                }
            }
            Some(Reply::Call { id }) => replacement = compact_call(&msg, &id, &mut results),
            None => {}
        }
        let text = replacement.as_deref().unwrap_or(line.as_str());
        output.write_all(text.as_bytes()).await?;
        output.flush().await?;
        if let (Some(_), Some((id, called, context))) = (replacement, listed) {
            delivered(&Delivery {
                id: &id,
                original: line.trim_end_matches(['\r', '\n']),
                called: &called,
                context: &context,
            });
        }
    }
}

pub async fn relay(
    argv: &[OsString],
    policy: impl FnMut() -> Option<PrunePolicy> + Send,
    results: impl FnMut(&str, &str) -> Option<String> + Send,
    delivered: impl FnMut(&Delivery<'_>) + Send,
) -> Result<i32> {
    let (program, arguments) = argv.split_first().context("missing MCP command")?;
    let mut command = Command::new(program);
    command.env_clear();
    for name in orbist_engine::execution::NativeLaunch::operational_env()
        .iter()
        .chain(orbist_engine::execution::NativeLaunch::system_home_env())
    {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        let dirs = std::env::split_paths(&path).filter(|dir| dir.is_absolute());
        let path = std::env::join_paths(dirs)?;
        if !path.is_empty() {
            command.env("PATH", path);
        }
    }
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let session = Mutex::new(Session::default());
    let result: Result<_> = async {
        let stdin = child.stdin.take().context("missing child stdin")?;
        let stdout = child.stdout.take().context("missing child stdout")?;
        let output = responses(stdout, &session, policy, results, delivered);
        tokio::pin!(output);
        tokio::select! {
            sent = requests(stdin, &session) => {
                sent?;
                timeout(GRACE, output).await??;
            }
            received = &mut output => received?,
        }
        Ok(timeout(GRACE, child.wait()).await??)
    }
    .await;
    if result.is_err() {
        #[cfg(unix)]
        if let Some(pid) = child.id() {
            let _group = std::process::Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .env_clear()
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _reaped = child.kill().await;
    }
    Ok(result?.code().unwrap_or(1))
}
