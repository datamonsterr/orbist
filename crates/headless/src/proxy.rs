use std::{
    collections::HashSet,
    ffi::OsString,
    io::{BufRead, Read},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use orbist_system1::{PrunePolicy, Savings, Tool, prune, savings};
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

#[derive(Default)]
struct Session {
    lists: HashSet<String>,
    called: HashSet<String>,
    disabled: bool,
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

    fn response(&mut self, msg: &Value) -> Option<(String, Vec<String>)> {
        if msg["method"] == "notifications/tools/list_changed" {
            self.lists.clear();
        }
        if msg.get("method").is_some() || self.lists.is_empty() {
            return None;
        }
        let id = msg["id"].to_string();
        if !self.lists.remove(&id) || !msg["result"]["tools"].is_array() {
            return None;
        }
        Some((id, self.called.iter().cloned().collect()))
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

pub(crate) fn reduce(line: &str, msg: &Value, policy: &PrunePolicy) -> Option<String> {
    let page: Page = serde_json::from_str(line).ok()?;
    let array = page.result.tools.get();
    let raw: Vec<&RawValue> = serde_json::from_str(array).ok()?;
    let tools = msg["result"]["tools"]
        .as_array()?
        .iter()
        .zip(&raw)
        .map(|(tool, bytes)| {
            Some(Tool {
                name: tool["name"].as_str()?.to_owned(),
                schema_bytes: bytes.get().len().try_into().ok()?,
                relevance: 0,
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

async fn responses(
    stdout: ChildStdout,
    session: &Mutex<Session>,
    mut policy: impl FnMut() -> Option<PrunePolicy>,
    mut delivered: impl FnMut(&str, Savings),
) -> Result<()> {
    let mut input = BufReader::new(stdout);
    let mut output = tokio::io::stdout();
    loop {
        let mut line = String::new();
        if (&mut input).take(LIMIT + 1).read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let msg = parse(&line)?;
        let page = session.lock().await.response(&msg);
        let replacement = page.and_then(|(id, called)| {
            let mut p = policy()?;
            p.called.extend(called);
            Some((id, reduce(&line, &msg, &p)?))
        });
        let text = replacement
            .as_ref()
            .map_or(line.as_str(), |(_, out)| out.as_str());
        output.write_all(text.as_bytes()).await?;
        output.flush().await?;
        if let Some((id, out)) = replacement {
            delivered(
                &id,
                savings(
                    line.trim_end_matches(['\r', '\n']),
                    out.trim_end_matches(['\r', '\n']),
                ),
            );
        }
    }
}

pub async fn relay(
    argv: &[OsString],
    policy: impl FnMut() -> Option<PrunePolicy> + Send,
    delivered: impl FnMut(&str, Savings) + Send,
) -> Result<i32> {
    let (program, arguments) = argv.split_first().context("missing MCP command")?;
    let mut child = Command::new(program)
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
        let output = responses(stdout, &session, policy, delivered);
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
        child.kill().await?;
    }
    Ok(result?.code().unwrap_or(1))
}
