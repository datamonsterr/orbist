use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use orbist_engine::{
    desktop::{self, Journal},
    execution::{
        self, Authentication, Harness, Host, Method, Probe, Programs, Scrubber, SignInError,
    },
};
use orbist_fleet::Coordinator;
use orbist_protocol::{AccountSignInState, AccountSignInView};

const KEPT_OUTPUT: usize = 64 * 1024;
const PATIENCE: Duration = Duration::from_mins(15);
const SILENCE: Duration = Duration::from_secs(15);
const SETTLE: Duration = Duration::from_millis(400);
const STEP: Duration = Duration::from_millis(100);
pub(crate) const NO_BROWSER: &str = if cfg!(unix) { "true" } else { "false" };

pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

struct Vendor {
    provider: &'static str,
    program: &'static str,
    home_variable: &'static str,
    login: &'static [&'static str],
    device: &'static [&'static str],
    status: &'static [&'static str],
    install: &'static str,
}

const CLAUDE: Vendor = Vendor {
    provider: "claude",
    program: "claude",
    home_variable: "CLAUDE_CONFIG_DIR",
    login: &["auth", "login", "--claudeai"],
    device: &["auth", "login", "--claudeai"],
    status: &["auth", "status", "--json"],
    install: "curl -fsSL https://claude.ai/install.sh | bash",
};

const AGY: Vendor = Vendor {
    provider: "antigravity",
    program: "agy",
    home_variable: "HOME",
    login: &["login", "--no-browser"],
    device: &["login", "--no-browser"],
    status: &["login", "--status"],
    install: "https://antigravity.google/",
};

const CODEX: Vendor = Vendor {
    provider: "codex",
    program: "codex",
    home_variable: "CODEX_HOME",
    login: &["login"],
    device: &["login", "--device-auth"],
    status: &["login", "status"],
    install: "npm i -g @openai/codex",
};

fn vendor(provider: &str) -> Result<(Harness, &'static Vendor), String> {
    orbist_trace::skip!("Pure provider lookup; the caller records the start");
    match provider {
        "antigravity" => Ok((Harness::Antigravity, &AGY)),
        "claude" => Ok((Harness::Claude, &CLAUDE)),
        "codex" => Ok((Harness::Codex, &CODEX)),
        other => Err(format!(
            "{other} has no command-line sign-in that Orbist can run"
        )),
    }
}

#[derive(Default)]
struct Progress {
    raw: Vec<u8>,
    url: Option<String>,
    device_code: Option<String>,
    needs_code: bool,
    declined: bool,
    tail: String,
    outcome: Option<Authentication>,
    received: u64,
}

struct Session {
    harness: Harness,
    vendor: &'static Vendor,
    account: String,
    root: PathBuf,
    version: Option<String>,
    progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
    input: Option<Box<dyn Write + Send>>,
    device: bool,
    settled: Option<(AccountSignInState, String)>,
    started: Instant,
}

impl Host for Session {
    fn probe(&mut self, _harness: Harness) -> Option<Probe> {
        orbist_trace::skip!("The installed version was probed when the sign-in started");
        self.version.clone().map(|version| Probe {
            version,
            methods: vec![Method::Subscription],
        })
    }

    fn authenticate(&mut self, _harness: Harness, _method: Method) -> Authentication {
        orbist_trace::skip!("Returns the finished CLI outcome; settle records it");
        self.progress
            .lock()
            .ok()
            .and_then(|mut progress| progress.outcome.take())
            .unwrap_or_else(|| Authentication::Failed("The sign-in has not finished".into()))
    }
}

impl Session {
    fn finished(&self) -> bool {
        orbist_trace::skip!("Read-only check polled on every service pass");
        self.progress
            .lock()
            .is_ok_and(|progress| progress.outcome.is_some())
    }

    fn recovery(&self) -> String {
        orbist_trace::skip!("Builds a command with a private path that must stay out of the trace");
        let arguments = if self.device {
            self.vendor.device
        } else {
            self.vendor.login
        };
        format!(
            "{}='{}' {} {}",
            self.vendor.home_variable,
            self.root.display(),
            self.vendor.program,
            arguments.join(" ")
        )
    }

    fn view(&self, id: &str) -> AccountSignInView {
        orbist_trace::skip!("Read-only projection; it carries one-time codes");
        let progress = self.progress.lock().ok();
        let shown = |pick: fn(&Progress) -> Option<String>| progress.as_deref().and_then(pick);
        let (state, detail) = self
            .settled
            .clone()
            .unwrap_or((AccountSignInState::Waiting, String::new()));
        let waiting = state == AccountSignInState::Waiting;
        let linkless = waiting && progress.as_deref().is_some_and(|p| p.url.is_none());
        let reason = if !linkless {
            ""
        } else if progress.as_deref().is_some_and(|p| p.declined) {
            "link_refused"
        } else if self.started.elapsed() >= SILENCE
            || progress.as_deref().is_some_and(|p| p.needs_code)
        {
            "link_missing"
        } else {
            ""
        };
        AccountSignInView {
            session: id.to_owned(),
            provider: self.vendor.provider.to_owned(),
            account: self.account.clone(),
            state,
            url: shown(|progress| progress.url.clone()).filter(|_| waiting),
            device_code: shown(|progress| progress.device_code.clone()).filter(|_| waiting),
            needs_code: waiting && progress.as_deref().is_some_and(|p| p.needs_code),
            reason: reason.to_owned(),
            detail,
            recovery: self.recovery(),
            install: if state == AccountSignInState::Missing {
                self.vendor.install.to_owned()
            } else {
                String::new()
            },
            existing: false,
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        orbist_trace::skip!("The cancel event is recorded where the session is removed");
        self.cancel.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub(crate) struct SignIns {
    sessions: BTreeMap<String, Session>,
    next: u64,
}

impl SignIns {
    pub(crate) fn start(
        &mut self,
        home: &mut Coordinator,
        data: &Path,
        programs: &Programs,
        provider: &str,
        (device, owner): (bool, &str),
        wake: Wake,
    ) -> Result<String, String> {
        let (harness, vendor) = vendor(provider)?;
        let account = new_account(home, &data.join("logins"), vendor.provider)?;
        let root = data.join("logins").join(&account);
        let installed = programs.resolve(vendor.program).is_some();
        let version = installed.then(|| {
            execution::probe_harness_version(programs, harness).unwrap_or_else(|| "unknown".into())
        });
        self.next += 1;
        let id = if owner == "owner" {
            format!("sign-in-{}", self.next)
        } else {
            format!("{owner}:sign-in-{}", self.next)
        };
        let mut session = Session {
            harness,
            vendor,
            account,
            root,
            version,
            progress: Arc::default(),
            cancel: Arc::default(),
            input: None,
            device,
            settled: None,
            started: Instant::now(),
        };
        orbist_trace::event!("account.sign_in_started", "session": id, "provider": vendor.provider,
            "installed": installed, "device": device);
        if installed {
            session.input = launch(&session, programs, wake).inspect_err(|_| {
                fs::remove_dir_all(&session.root).ok();
            })?;
        } else {
            settle(home, &id, &mut session);
        }
        self.sessions.insert(id.clone(), session);
        Ok(id)
    }

    pub(crate) fn code(&mut self, session: &str, code: &str) -> Result<(), String> {
        orbist_trace::event!("account.sign_in_code", "session": session);
        let code = code.trim();
        if code.is_empty() || code.contains(['\r', '\n']) {
            return Err("Paste the single code the sign-in page shows".into());
        }
        let input = self
            .sessions
            .get_mut(session)
            .filter(|held| held.settled.is_none())
            .and_then(|held| held.input.as_mut())
            .ok_or("This sign-in is no longer waiting")?;
        let enter = if cfg!(unix) { '\r' } else { '\n' };
        input
            .write_all(format!("{code}{enter}").as_bytes())
            .and_then(|()| input.flush())
            .map_err(|error| error.to_string())
    }

    pub(crate) fn cancel(&mut self, session: &str) -> Result<(), String> {
        let held = self
            .sessions
            .remove(session)
            .ok_or("No such sign-in is open")?;
        let signed_in = matches!(held.settled, Some((AccountSignInState::SignedIn, _)));
        orbist_trace::event!("account.sign_in_closed", "session": session, "signed_in": signed_in);
        held.cancel.store(true, Ordering::SeqCst);
        if !signed_in && (held.finished_or_missing() || held.finished()) {
            fs::remove_dir_all(&held.root).ok();
        }
        Ok(())
    }

    pub(crate) fn settle(&mut self, home: &mut Coordinator) -> bool {
        orbist_trace::skip!("Polled on every service pass; settle records each outcome");
        let mut changed = false;
        for (id, session) in &mut self.sessions {
            if session.settled.is_none() && session.finished() {
                settle(home, id, session);
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn views(&self) -> Vec<AccountSignInView> {
        orbist_trace::skip!("Read-only projection of open sign-ins");
        self.sessions
            .iter()
            .map(|(id, session)| session.view(id))
            .collect()
    }
}

impl Session {
    fn finished_or_missing(&self) -> bool {
        orbist_trace::skip!("Read-only check; cancel records the decision");
        self.version.is_none() || self.settled.is_some()
    }
}

fn settle(home: &mut Coordinator, id: &str, session: &mut Session) {
    let harness = session.harness;
    let outcome = Scrubber::new(Vec::new())
        .map_err(|error| error.to_string())
        .map(|scrubber| {
            execution::connect(
                &mut Journal(home),
                session,
                &scrubber,
                harness,
                Method::Subscription,
            )
        });
    let settled = match outcome {
        Err(reason) => (AccountSignInState::Failed, reason),
        Ok(outcome) => match outcome {
            Ok(_) => (AccountSignInState::SignedIn, String::new()),
            Err(SignInError::Missing) => (
                AccountSignInState::Missing,
                format!(
                    "{} is not installed on this computer",
                    session.vendor.program
                ),
            ),
            Err(SignInError::Failed(reason)) => (
                AccountSignInState::Failed,
                reason
                    .value()
                    .as_str()
                    .map_or_else(String::new, str::to_owned),
            ),
            Err(other) => (AccountSignInState::Failed, other.to_string()),
        },
    };
    orbist_trace::event!("account.sign_in_settled", "session": id,
        "provider": session.vendor.provider, "state": settled.0);
    session.settled = Some(settled);
}

fn new_account(home: &Coordinator, logins: &Path, provider: &str) -> Result<String, String> {
    orbist_trace::skip!("Creates a private login folder; the start event records the session");
    let taken: Vec<String> = desktop::accounts(home)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|account| account.sign_in.identity)
        .collect();
    fs::create_dir_all(logins).map_err(|error| error.to_string())?;
    for number in 1..10_000 {
        let account = format!("{provider}-{number}");
        if taken.contains(&account) {
            continue;
        }
        match private_folder(&logins.join(&account)) {
            Ok(()) => return Ok(account),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("No free account name is left".into())
}

fn private_folder(path: &Path) -> io::Result<()> {
    orbist_trace::skip!("Filesystem helper for new_account");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

fn vendor_command(
    session: &Session,
    programs: &Programs,
    arguments: &[&str],
) -> io::Result<Command> {
    orbist_trace::skip!("Builds a command with private paths; callers record the outcome");
    let mut launch = execution::native_launch(session.harness, &session.root)
        .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
    launch.arguments = arguments
        .iter()
        .map(|&argument| argument.to_owned())
        .collect();
    let mut command = launch.command(programs)?;
    command.env("BROWSER", NO_BROWSER);
    Ok(command)
}

fn launch(
    session: &Session,
    programs: &Programs,
    wake: Wake,
) -> Result<Option<Box<dyn Write + Send>>, String> {
    let arguments = if session.device {
        session.vendor.device
    } else {
        session.vendor.login
    };
    let mut command = vendor_command(session, programs, arguments).map_err(|e| e.to_string())?;
    command.env("NO_BROWSER", "1");
    let status = vendor_command(session, programs, session.vendor.status)
        .map_err(|error| error.to_string())?;
    let (output, input) = attach(&mut command).map_err(|error| error.to_string())?;
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    drop(command);
    let input = input.or_else(|| {
        child
            .stdin
            .take()
            .map(|stdin| Box::new(stdin) as Box<dyn Write + Send>)
    });
    orbist_trace::event!("account.sign_in_launched", "provider": session.vendor.provider);
    let progress = Arc::clone(&session.progress);
    let (finished, read) = mpsc::channel();
    let reader_progress = Arc::clone(&progress);
    let reader_wake = Arc::clone(&wake);
    thread::spawn(move || {
        relay(output, &reader_progress, &reader_wake);
        finished.send(()).ok();
    });
    let timer_wake = Arc::clone(&wake);
    let timer_cancel = Arc::clone(&session.cancel);
    thread::spawn(move || {
        thread::sleep(SILENCE);
        if !timer_cancel.load(Ordering::SeqCst) {
            timer_wake();
        }
    });
    let cancel = Arc::clone(&session.cancel);
    let account = session.account.clone();
    let root = session.root.clone();
    let claude = session.harness == Harness::Claude;
    thread::spawn(move || {
        let outcome = watch(child, &cancel, status, claude, &read, &progress, account);
        if let Ok(mut held) = progress.lock() {
            if cancel.load(Ordering::SeqCst) {
                fs::remove_dir_all(&root).ok();
            } else {
                held.outcome = Some(outcome);
            }
        }
        wake();
    });
    Ok(input)
}

fn watch(
    mut child: std::process::Child,
    cancel: &AtomicBool,
    mut status: Command,
    claude: bool,
    read: &mpsc::Receiver<()>,
    progress: &Mutex<Progress>,
    account: String,
) -> Authentication {
    orbist_trace::skip!("Background wait on the vendor CLI; settle records the outcome");
    let deadline = Instant::now() + PATIENCE;
    let exit = loop {
        if cancel.load(Ordering::SeqCst) || Instant::now() >= deadline {
            stop(&mut child);
            if cancel.load(Ordering::SeqCst) {
                return Authentication::Cancelled;
            }
            return Authentication::Failed("The sign-in timed out".into());
        }
        match child.try_wait() {
            Ok(Some(exit)) => break exit,
            Ok(None) => thread::sleep(STEP),
            Err(error) => return Authentication::Failed(error.to_string()),
        }
    };
    read.recv_timeout(Duration::from_secs(1)).ok();
    let tail = progress.lock().map_or_default(|held| held.tail.clone());
    if !exit.success() {
        return Authentication::Failed(summary(&tail, &exit.to_string()));
    }
    let checked = status.stdin(Stdio::null()).stderr(Stdio::null()).output();
    match checked {
        Ok(output) if output.status.success() && (!claude || logged_in(&output.stdout)) => {
            Authentication::Identity(account)
        }
        Ok(_) => Authentication::Failed(summary(
            &tail,
            "The CLI finished but its status check reports no sign-in",
        )),
        Err(error) => Authentication::Failed(error.to_string()),
    }
}

fn stop(child: &mut std::process::Child) {
    orbist_trace::skip!("Process cleanup; watch records the cancelled outcome");
    #[cfg(unix)]
    rustix::process::kill_process_group(
        rustix::process::Pid::from_child(child),
        rustix::process::Signal::KILL,
    )
    .ok();
    child.kill().ok();
    child.wait().ok();
}

fn logged_in(stdout: &[u8]) -> bool {
    orbist_trace::skip!("Pure status parse; the status output is not traced");
    serde_json::from_slice::<serde_json::Value>(stdout)
        .is_ok_and(|status| status["loggedIn"] == serde_json::Value::Bool(true))
}

fn summary(tail: &str, fallback: &str) -> String {
    orbist_trace::skip!("Pure failure text assembly");
    if tail.contains("OAuth error: Invalid code") {
        return "Invalid code".into();
    }
    if tail.contains("access_denied") {
        return "access_denied".into();
    }
    fallback.to_owned()
}

fn refresh_link(held: &mut Progress, text: &str, settled: bool) {
    orbist_trace::skip!("Link policy over scrubbed output; refusals record a fixed reason code");
    let joined = unwrapped(text, settled);
    let Some(url) = vendor_url(&joined) else {
        return;
    };
    let complete = joined
        .split_once(&url)
        .is_some_and(|(_, rest)| rest.starts_with(char::is_whitespace));
    if !complete {
        return;
    }
    let extends = |old: &str| url.len() > old.len() && url.starts_with(old);
    match refusal(&url) {
        None if held.url.is_none() || held.url.as_deref().is_some_and(extends) => {
            held.url = Some(url);
        }
        None => {}
        Some(reason) => {
            if !held.declined {
                orbist_trace::event!("account.sign_in_link_refused", "reason": reason);
            }
            held.declined = true;
            if held.url.as_deref().is_some_and(|old| url.starts_with(old)) {
                held.url = None;
            }
        }
    }
}

fn settle_later(progress: Arc<Mutex<Progress>>, wake: Wake, seen: u64) {
    orbist_trace::skip!("Waits for quiet output before offering a link whose end is unknown");
    thread::spawn(move || {
        thread::sleep(SETTLE);
        let Ok(mut held) = progress.lock() else {
            return;
        };
        if held.received != seen {
            return;
        }
        let before = (held.url.clone(), held.declined);
        let text = plain(&held.raw);
        refresh_link(&mut held, &text, true);
        let changed = before != (held.url.clone(), held.declined);
        drop(held);
        if changed {
            wake();
        }
    });
}

fn relay(mut output: impl Read, progress: &Arc<Mutex<Progress>>, wake: &Wake) {
    orbist_trace::skip!("Streams vendor CLI output, which may carry one-time codes");
    let mut buffer = [0_u8; 4096];
    loop {
        let read = output.read(&mut buffer).unwrap_or(0);
        let Ok(mut held) = progress.lock() else {
            return;
        };
        let ended = read == 0;
        held.raw.extend_from_slice(&buffer[..read]);
        held.received += 1;
        if held.raw.len() > KEPT_OUTPUT {
            let excess = held.raw.len() - KEPT_OUTPUT;
            held.raw.drain(..excess);
        }
        let text = plain(&held.raw);
        let before = (
            held.url.clone(),
            held.device_code.clone(),
            held.needs_code,
            held.declined,
        );
        refresh_link(&mut held, &text, ended);
        let unsettled =
            !ended && held.url.is_none() && unwrapped(&text, false) != unwrapped(&text, true);
        held.device_code = text
            .lines()
            .filter(|line| !line.contains("://") && !line.contains('='))
            .find_map(device_code);
        held.needs_code = asks_for_code(&text);
        if held.needs_code && !before.2 && held.url.is_none() {
            orbist_trace::event!("account.sign_in_link_missing", "reason": "code_prompt_without_link");
        }
        held.tail = text;
        let changed = before
            != (
                held.url.clone(),
                held.device_code.clone(),
                held.needs_code,
                held.declined,
            );
        let seen = held.received;
        drop(held);
        if unsettled {
            settle_later(Arc::clone(progress), Arc::clone(wake), seen);
        }
        if changed {
            wake();
        }
        if ended {
            return;
        }
    }
}

const SECRET_MARKS: [&str; 10] = [
    "token",
    "secret",
    "password",
    "passwd",
    "verifier",
    "session",
    "apikey",
    "bearer",
    "authorizationcode",
    "credential",
];

const REQUEST_KEYS: [&str; 25] = [
    "organizationuuid",
    "includegrantedscopes",
    "authuser",
    "selectaccount",
    "originator",
    "codexclisimplifiedflow",
    "idtokenaddorganizations",
    "responsetype",
    "clientid",
    "redirecturi",
    "scope",
    "state",
    "codechallenge",
    "codechallengemethod",
    "nonce",
    "prompt",
    "loginhint",
    "accesstype",
    "audience",
    "resource",
    "responsemode",
    "display",
    "maxage",
    "uilocales",
    "claims",
];

const DECODE_ROUNDS: usize = 6;

fn percent_decoded(text: &str) -> String {
    orbist_trace::skip!("Pure percent decoding of link text");
    let mut current = text.to_owned();
    for _ in 0..DECODE_ROUNDS {
        let bytes = current.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            let pair = bytes
                .get(at + 1..at + 3)
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            match (bytes[at], pair) {
                (b'%', Some(byte)) => {
                    out.push(byte);
                    at += 3;
                }
                (byte, _) => {
                    out.push(byte);
                    at += 1;
                }
            }
        }
        let next = String::from_utf8_lossy(&out).into_owned();
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn secret_key(key: &str) -> bool {
    orbist_trace::skip!("Pure link policy; the caller records a fixed reason code");
    if key.len() > 40 {
        return false;
    }
    let key = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    !REQUEST_KEYS.contains(&key.as_str()) && SECRET_MARKS.iter().any(|mark| key.contains(mark))
}

fn forbidden_pair(pair: &str) -> bool {
    orbist_trace::skip!("Pure link policy; the caller records a fixed reason code");
    let Some((key, value)) = pair.split_once('=') else {
        return secret_key(pair);
    };
    if key.eq_ignore_ascii_case("code") {
        return !value.eq_ignore_ascii_case("true");
    }
    secret_key(key)
}

fn refusal(url: &str) -> Option<&'static str> {
    orbist_trace::skip!("Pure link policy; the caller records a fixed reason code");
    if url
        .chars()
        .any(|c| c.is_control() || matches!(c, '#' | '@' | '\\'))
    {
        return Some("forbidden_character");
    }
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let allowed = path.ends_with("/device")
        || path.ends_with("/authorize")
        || path.starts_with("https://accounts.google.com/")
        || path.starts_with("https://antigravity.google/");
    if !allowed {
        return Some("path");
    }
    let query = percent_decoded(query);
    let issued = query
        .split(['&', '?', ';'])
        .any(|pair| forbidden_pair(pair.trim()));
    issued.then_some("issued_secret")
}

enum Piece {
    Link,
    Word,
    Other,
}

fn piece(more: &str, width: usize) -> Piece {
    orbist_trace::skip!("Pure terminal text classification");
    let size = more.chars().count();
    let linked = size > 0
        && size <= width
        && more
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._~%&=+/:?!$*,;".contains(c));
    if !linked {
        return Piece::Other;
    }
    let body = more.trim_end_matches(['.', ',', ':', ';', '!', '?']);
    if size < width && body.chars().all(|c| c.is_ascii_alphabetic()) {
        Piece::Word
    } else {
        Piece::Link
    }
}

fn unwrapped(text: &str, settled: bool) -> String {
    orbist_trace::skip!("Pure terminal text cleanup");
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::with_capacity(text.len());
    let mut next = 0;
    while next < lines.len() {
        let mut line = lines[next].trim_end().to_owned();
        let width = line.chars().count();
        next += 1;
        let wrapped = (8..=1000).contains(&width)
            && line
                .split_whitespace()
                .next_back()
                .is_some_and(|last| last.contains("https://"));
        let mut open = false;
        let mut full = true;
        while wrapped && let Some(more) = lines.get(next).map(|more| more.trim_end()) {
            match piece(more, width) {
                Piece::Other => break,
                Piece::Word => {
                    open = true;
                    break;
                }
                Piece::Link => {
                    line.push_str(more);
                    next += 1;
                    full = more.chars().count() == width;
                    if !full {
                        break;
                    }
                }
            }
        }
        if open || (wrapped && full && !settled && next >= lines.len() && text.ends_with('\n')) {
            line.push('"');
        }
        out.push_str(&line);
        if next < lines.len() || text.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

pub(crate) fn plain(raw: &[u8]) -> String {
    orbist_trace::skip!("Pure terminal text cleanup");
    let text = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(next) = chars.next() {
        match next {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for following in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&following) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    let mut body = String::new();
                    while let Some(following) = chars.next() {
                        if following == '\u{7}' {
                            break;
                        }
                        if following == '\u{1b}' {
                            chars.next_if_eq(&'\\');
                            break;
                        }
                        body.push(following);
                    }
                    if let Some(target) = body
                        .strip_prefix("8;")
                        .and_then(|rest| rest.split_once(';').map(|(_, target)| target))
                        && !target.is_empty()
                    {
                        out.push(' ');
                        out.push_str(target);
                        out.push(' ');
                    }
                }
                _ => {}
            },
            '\r' => {}
            other if other.is_control() && other != '\n' && other != '\t' => {}
            other => out.push(other),
        }
    }
    out
}

pub(crate) use orbist_protocol::account::vendor_url;

pub(crate) fn device_code(text: &str) -> Option<String> {
    orbist_trace::skip!("Pure device code parse");
    text.split_whitespace()
        .map(|token| token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-'))
        .rfind(|token| {
            let mut parts = token.split('-');
            let (Some(left), Some(right), None) = (parts.next(), parts.next(), parts.next()) else {
                return false;
            };
            [left, right].iter().all(|part| {
                (4..=8).contains(&part.len())
                    && part
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            }) && token.chars().any(|c| c.is_ascii_uppercase())
        })
        .map(str::to_owned)
}

fn asks_for_code(text: &str) -> bool {
    orbist_trace::skip!("Pure prompt detection");
    let lower = text.to_lowercase();
    [
        "paste code",
        "paste the code",
        "paste the authorization code",
        "enter the code",
    ]
    .iter()
    .any(|prompt| lower.contains(prompt))
}

type Attached = (Box<dyn Read + Send>, Option<Box<dyn Write + Send>>);

#[cfg(unix)]
fn attach(command: &mut Command) -> io::Result<Attached> {
    use rustix::{
        fs::{Mode, OFlags},
        pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt},
        termios::{Winsize, tcsetwinsize},
    };
    orbist_trace::skip!(
        "Claude needs a terminal for output and wide columns keep sign-in links intact"
    );
    let main = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    rustix::io::fcntl_setfd(&main, rustix::io::FdFlags::CLOEXEC)?;
    grantpt(&main)?;
    unlockpt(&main)?;
    let name = ptsname(&main, Vec::new())?;
    let side = rustix::fs::open(
        name.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    tcsetwinsize(
        &side,
        Winsize {
            ws_row: 40,
            ws_col: 1000,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )?;
    let side = fs::File::from(side);
    std::os::unix::process::CommandExt::process_group(command, 0);
    command
        .stdin(side.try_clone()?)
        .stdout(side.try_clone()?)
        .stderr(side);
    let main = fs::File::from(main);
    let writer = main.try_clone()?;
    Ok((Box::new(main), Some(Box::new(writer))))
}

#[cfg(not(unix))]
fn attach(command: &mut Command) -> io::Result<Attached> {
    orbist_trace::skip!("Pipe plumbing for the vendor CLI");
    let (reader, writer) = io::pipe()?;
    command
        .stdin(Stdio::piped())
        .stdout(writer.try_clone()?)
        .stderr(writer);
    Ok((Box::new(reader), None))
}

pub(crate) mod forge;

pub(crate) fn worker_login(data: &Path, programs: &Programs) -> io::Result<mpsc::Receiver<bool>> {
    orbist_trace::event!("account.worker_login_started");
    let (done, result) = mpsc::channel();
    let root = data.join("logins").join("codex-device");
    if !root.is_dir() {
        fs::create_dir_all(data.join("logins"))?;
        private_folder(&root)?;
    }
    let mut launch = execution::native_launch(Harness::Codex, &root)
        .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
    launch.arguments = CODEX.device.iter().map(|s| (*s).to_owned()).collect();
    let terminal = fs::OpenOptions::new().write(true).open(if cfg!(windows) {
        "CONOUT$"
    } else {
        "/dev/tty"
    })?;
    let mut child = launch
        .command(programs)?
        .env("BROWSER", NO_BROWSER)
        .env("NO_BROWSER", "1")
        .stdin(Stdio::null())
        .stdout(terminal.try_clone()?)
        .stderr(terminal)
        .spawn()?;
    thread::spawn(move || {
        let ok = child.wait().is_ok_and(|s| s.success());
        orbist_trace::event!("account.worker_login_finished","ok":ok);
        done.send(ok).ok();
    });
    Ok(result)
}

#[cfg(test)]
mod tests;
