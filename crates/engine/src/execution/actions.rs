use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use orbist_domain::recovery::EffectOutcome;
use orbist_fleet::{Durable, ReplicaError};
use orbist_policy::Operation;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    effects::{Admission, EffectError, ExternalService, effect, invoke, reconcile},
    gate::{self, Authority, Refused, Request},
    programs::Programs,
    scrub::Scrubber,
};

pub const ACTIONS: [&str; 5] = [
    "git.push",
    "github.pull-request",
    "file.write",
    "mcp.call",
    "browser.sign-in",
];

const MCP_PROTOCOL: &str = "2025-11-25";
const MCP_PATIENCE: Duration = Duration::from_secs(60);

#[cfg(target_os = "macos")]
const OPENER: (&str, &[&str]) = ("open", &[]);
#[cfg(windows)]
const OPENER: (&str, &[&str]) = ("rundll32", &["url.dll,FileProtocolHandler"]);
#[cfg(not(any(target_os = "macos", windows)))]
const OPENER: (&str, &[&str]) = ("xdg-open", &[]);

#[derive(Debug, thiserror::Error)]
pub enum ActionError {
    #[error("the action is malformed: {0}")]
    Malformed(String),
    #[error("{0} is not installed")]
    Unavailable(String),
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error(transparent)]
    Effect(#[from] EffectError),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

enum Target {
    Push {
        git: PathBuf,
        directory: PathBuf,
        remote: String,
        commit: String,
        reference: String,
    },
    PullRequest {
        gh: PathBuf,
        repository: String,
        head: String,
        base: String,
        title: String,
        body: String,
    },
    File {
        path: PathBuf,
        contents: String,
    },
    Mcp {
        server: PathBuf,
        command: Vec<String>,
        tool: String,
        arguments: Value,
    },
    SignIn {
        opener: PathBuf,
        url: String,
    },
}

struct Action<'a> {
    target: Target,
    scrubber: &'a Scrubber,
}

fn malformed(what: &str) -> ActionError {
    ActionError::Malformed(what.to_owned())
}

fn input(operation: &Operation, name: &str) -> Result<String, ActionError> {
    operation
        .inputs
        .get(name)
        .cloned()
        .ok_or_else(|| malformed(name))
}

fn plain(value: String, name: &str) -> Result<String, ActionError> {
    let hostile = value.is_empty()
        || value.starts_with('-')
        || value.starts_with('+')
        || value.contains("::")
        || value.contains(|character: char| character.is_control());
    if hostile {
        return Err(malformed(name));
    }
    Ok(value)
}

fn reference_name(value: String, name: &str) -> Result<String, ActionError> {
    let value = plain(value, name)?;
    if value.contains(|character: char| character == ':' || character.is_whitespace()) {
        return Err(malformed(name));
    }
    Ok(value)
}

fn program(programs: &Programs, name: &str) -> Result<PathBuf, ActionError> {
    programs
        .resolve(name)
        .ok_or_else(|| ActionError::Unavailable(name.to_owned()))
}

fn inside(root: &Path, relative: &str) -> Result<PathBuf, ActionError> {
    let relative = Path::new(relative);
    let normal = relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    if !normal || relative.file_name().is_none() {
        return Err(malformed("path"));
    }
    let root = fs::canonicalize(root).map_err(|_| malformed("destination"))?;
    let path = root.join(relative);
    let existing = path
        .ancestors()
        .find(|ancestor| ancestor.symlink_metadata().is_ok())
        .ok_or_else(|| malformed("path"))?;
    let resolved = fs::canonicalize(existing).map_err(|_| malformed("path"))?;
    if !resolved.starts_with(&root) {
        return Err(malformed("path"));
    }
    Ok(path)
}

impl Target {
    fn of(programs: &Programs, operation: &Operation) -> Result<Self, ActionError> {
        let destination = operation.destination.clone();
        Ok(match operation.action.as_str() {
            "git.push" => {
                let commit = input(operation, "commit")?;
                if !matches!(commit.len(), 40 | 64)
                    || !commit.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(malformed("commit"));
                }
                let branch = reference_name(input(operation, "branch")?, "branch")?;
                Self::Push {
                    directory: input(operation, "directory")?.into(),
                    remote: plain(destination, "destination")?,
                    commit,
                    reference: format!("refs/heads/{branch}"),
                    git: program(programs, "git")?,
                }
            }
            "github.pull-request" => Self::PullRequest {
                repository: plain(destination, "destination")?,
                head: reference_name(input(operation, "head")?, "head")?,
                base: reference_name(input(operation, "base")?, "base")?,
                title: input(operation, "title")?,
                body: input(operation, "body")?,
                gh: program(programs, "gh")?,
            },
            "file.write" => Self::File {
                path: inside(Path::new(&destination), &input(operation, "path")?)?,
                contents: input(operation, "contents")?,
            },
            "mcp.call" => Self::Mcp {
                command: serde_json::from_str(&input(operation, "command")?)
                    .map_err(|_| malformed("command"))?,
                tool: input(operation, "tool")?,
                arguments: serde_json::from_str(&input(operation, "arguments")?)
                    .map_err(|_| malformed("arguments"))?,
                server: program(programs, &plain(destination, "destination")?)?,
            },
            "browser.sign-in" => {
                if !destination.starts_with("https://") {
                    return Err(malformed("destination"));
                }
                Self::SignIn {
                    url: plain(destination, "destination")?,
                    opener: program(programs, OPENER.0)?,
                }
            }
            _ => return Err(malformed("action")),
        })
    }
}

fn output(command: &mut Command) -> Option<String> {
    let finished = command.stdin(Stdio::null()).output().ok()?;
    finished
        .status
        .success()
        .then(|| String::from_utf8_lossy(&finished.stdout).trim().to_owned())
}

fn pushing(git: &Path, directory: &Path) -> Command {
    let mut command = Command::new(git);
    command
        .arg("-C")
        .arg(directory)
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}

fn hub(gh: &Path, verb: &str, repository: &str, head: &str, base: &str) -> Command {
    let mut command = Command::new(gh);
    command
        .args(["pr", verb])
        .arg(format!("--repo={repository}"))
        .arg(format!("--head={head}"))
        .arg(format!("--base={base}"))
        .env("GH_PROMPT_DISABLED", "1");
    command
}

fn digest(contents: &str) -> String {
    Sha256::digest(contents.as_bytes())
        .iter()
        .fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            let _infallible = write!(hex, "{byte:02x}");
            hex
        })
}

fn write(path: &Path, contents: &str) -> Option<String> {
    let parent = path.parent()?;
    fs::create_dir_all(parent).ok()?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).ok()?;
    staged.write_all(contents.as_bytes()).ok()?;
    staged.as_file().sync_all().ok()?;
    staged.persist(path).ok()?;
    Some(digest(contents))
}

fn send(server: &mut Child, message: &Value) -> Option<()> {
    let stdin = server.stdin.as_mut()?;
    writeln!(stdin, "{message}").ok()?;
    stdin.flush().ok()
}

fn answer(lines: &Receiver<String>, id: u64, deadline: Instant) -> Option<Value> {
    loop {
        let line = lines
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()?;
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message.get("id").and_then(Value::as_u64) == Some(id) && message.get("method").is_none()
        {
            return Some(message);
        }
    }
}

fn converse(server: &mut Child, method: &str, params: &Value, patience: Duration) -> Option<Value> {
    orbist_trace::skip!("MCP transport carries private tool arguments and responses");
    let stdout = server.stdout.take()?;
    let (sender, lines) = mpsc::sync_channel(8);
    thread::spawn(move || {
        for line in BufReader::new(stdout.take(4 << 20))
            .lines()
            .map_while(Result::ok)
        {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + patience;
    send(
        server,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": MCP_PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "orbist", "version": env!("CARGO_PKG_VERSION")},
        }}),
    )?;
    answer(&lines, 1, deadline)?.get("result")?;
    send(
        server,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )?;
    send(
        server,
        &json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params}),
    )?;
    answer(&lines, 2, deadline)
}

fn call(server: &Path, command: &[String], tool: &str, arguments: &Value) -> Option<String> {
    orbist_trace::skip!("The effect journal records the admitted MCP call");
    let reply = mcp_request(
        server,
        command,
        "tools/call",
        &json!({"name":tool,"arguments":arguments}),
        MCP_PATIENCE,
    )?;
    reply
        .get("result")
        .or_else(|| reply.get("error"))
        .map(Value::to_string)
}

#[must_use]
pub fn mcp_request(
    server: &Path,
    command: &[String],
    method: &str,
    params: &Value,
    patience: Duration,
) -> Option<Value> {
    orbist_trace::skip!("MCP transport must not trace endpoint configuration");
    let mut child = Command::new(server)
        .args(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let reply = converse(&mut child, method, params, patience);
    drop(child.kill());
    drop(child.wait());
    reply
}

impl Action<'_> {
    fn perform(&self) -> Option<String> {
        orbist_trace::skip!("action.execute records the outcome after invocation");
        match &self.target {
            Target::Push {
                git,
                directory,
                remote,
                commit,
                reference,
            } => output(
                pushing(git, directory)
                    .args(["push", "--quiet", remote])
                    .arg(format!("{commit}:{reference}")),
            )
            .map(|_| commit.clone()),
            Target::PullRequest {
                gh,
                repository,
                head,
                base,
                title,
                body,
            } => output(
                hub(gh, "create", repository, head, base)
                    .arg(format!("--title={title}"))
                    .arg(format!("--body={body}")),
            )?
            .lines()
            .last()
            .map(str::to_owned),
            Target::File { path, contents } => write(path, contents),
            Target::Mcp {
                server,
                command,
                tool,
                arguments,
            } => call(server, command, tool, arguments),
            Target::SignIn { opener, url } => {
                super::opener::run_opener(opener, OPENER.1, url).map(|()| url.clone())
            }
        }
    }

    fn observe(&self) -> (EffectOutcome, Option<String>) {
        orbist_trace::skip!("Read-only observation, reconcile records the outcome");
        let applied = |result: Option<String>| match result {
            Some(result) => (EffectOutcome::ConfirmedSuccess, Some(result)),
            None => (EffectOutcome::ConfirmedNotApplied, None),
        };
        let unknown = (EffectOutcome::Uncertain, None);
        match &self.target {
            Target::Push {
                git,
                directory,
                remote,
                commit,
                reference,
            } => output(pushing(git, directory).args(["ls-remote", remote, reference])).map_or(
                unknown,
                |listed| {
                    applied(
                        listed
                            .split_whitespace()
                            .next()
                            .filter(|found| found == commit)
                            .map(str::to_owned),
                    )
                },
            ),
            Target::PullRequest {
                gh,
                repository,
                head,
                base,
                title,
                ..
            } => output(
                hub(gh, "list", repository, head, base).args(["--state=all", "--json=url,title"]),
            )
            .and_then(|listed| serde_json::from_str::<Vec<Value>>(&listed).ok())
            .map_or(unknown, |listed| {
                applied(
                    listed
                        .iter()
                        .filter(|found| found["title"].as_str() == Some(title))
                        .find_map(|found| found["url"].as_str().map(str::to_owned)),
                )
            }),
            Target::File { path, contents } => match fs::read(path) {
                Ok(found) if found == contents.as_bytes() => applied(Some(digest(contents))),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => applied(None),
                _ => unknown,
            },
            Target::Mcp { .. } | Target::SignIn { .. } => unknown,
        }
    }

    fn masked(&self, result: &str) -> String {
        let masked = self.scrubber.text(result);
        masked.value().as_str().unwrap_or_default().to_owned()
    }
}

impl ExternalService for Action<'_> {
    fn invoke(&mut self, _effect: &str, _operation: &str) -> Option<String> {
        self.perform().map(|result| self.masked(&result))
    }

    fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
        let (outcome, result) = self.observe();
        (outcome, result.map(|result| self.masked(&result)))
    }
}

pub fn reconcile_action(
    journal: &mut impl Durable,
    programs: &Programs,
    task: &str,
    id: &str,
) -> Result<(), ActionError> {
    orbist_trace::event!("effect.review_requested", "task": task);
    let record = effect(journal, id)?.ok_or(EffectError::Unknown)?;
    let operation: Operation =
        serde_json::from_str(&record.operation).map_err(|_| EffectError::Changed)?;
    if operation.task != task || record.awaits_retry() || record.result.is_some() {
        return Err(EffectError::Changed.into());
    }
    let scrubber = Scrubber::new([]).map_err(|_| malformed("scrubber"))?;
    let mut action = Action {
        target: Target::of(programs, &operation)?,
        scrubber: &scrubber,
    };
    reconcile(journal, &mut action, id)?;
    Ok(())
}

#[allow(clippy::missing_errors_doc)]
pub fn act(
    journal: &mut impl Durable,
    home: &impl Authority,
    programs: &Programs,
    scrubber: &Scrubber,
    request: &Request<'_>,
) -> Result<String, ActionError> {
    if request.peer != home.identity() && home.confirms(request.peer).is_err() {
        return Err(Refused::Unverifiable.into());
    }
    let mut action = Action {
        target: Target::of(programs, request.operation)?,
        scrubber,
    };
    let trace = |outcome: &str| {
        orbist_trace::event!("action.execute", "task": request.operation.task,
            "action": request.operation.action, "effect": request.effect, "outcome": outcome);
    };
    if let Some(record) = effect(journal, request.effect)?
        && record.result.is_none()
        && !record.awaits_retry()
    {
        if record.operation != gate::scope_of(request.operation).map_err(ReplicaError::from)? {
            return Err(EffectError::Changed.into());
        }
        reconcile(journal, &mut action, request.effect)?;
        if let Some(result) = effect(journal, request.effect)?.and_then(|found| found.result) {
            trace("reconciled");
            return Ok(result);
        }
    }
    match gate::commit(journal, home, request)? {
        Admission::Recorded(result) => {
            trace("recorded");
            Ok(result)
        }
        Admission::Invoke(committed) => {
            let outcome = invoke(journal, &mut action, committed);
            trace(if outcome.is_ok() { "invoked" } else { "error" });
            Ok(outcome?)
        }
    }
}
