use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use orbist_engine::{
    desktop::Journal,
    execution::{
        self, Authentication, ForgeHost, ForgeMethod, NativeLaunch, Programs, Scrubber, SignInError,
    },
};
use orbist_fleet::Coordinator;
use orbist_protocol::{AccountSignInState, AccountSignInView};

use super::{Progress, Wake, private_folder, relay, watch};

struct Forge {
    name: &'static str,
    program: &'static str,
    home_variable: &'static str,
    login: &'static [&'static str],
    status: &'static [&'static str],
    user: &'static [&'static str],
    logout: &'static [&'static str],
    host_login: &'static str,
    install: &'static str,
}

#[cfg(target_os = "macos")]
const INSTALL_GH: &str = "brew install gh";
#[cfg(windows)]
const INSTALL_GH: &str = "winget install --id GitHub.cli";
#[cfg(not(any(target_os = "macos", windows)))]
const INSTALL_GH: &str = "sudo apt install gh";

const GITHUB: Forge = Forge {
    name: "github",
    program: "gh",
    home_variable: "GH_CONFIG_DIR",
    login: &[
        "auth",
        "login",
        "--hostname",
        "github.com",
        "--git-protocol",
        "https",
        "--web",
        "--clipboard=false",
        "--insecure-storage",
    ],
    status: &["auth", "status", "--hostname", "github.com"],
    user: &["api", "user", "--jq", ".login"],
    logout: &["auth", "logout", "--hostname", "github.com"],
    host_login: "gh auth login --hostname github.com",
    install: INSTALL_GH,
};

fn forge(name: &str) -> Result<&'static Forge, String> {
    orbist_trace::skip!("Pure forge lookup; the caller records the start");
    match name {
        "github" => Ok(&GITHUB),
        other => Err(format!("{other} has no device sign-in that Orbist can run")),
    }
}

struct Session {
    forge: &'static Forge,
    root: PathBuf,
    existing: bool,
    installed: bool,
    host: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    identity: String,
    settled: Option<(AccountSignInState, String)>,
}

impl ForgeHost for Session {
    fn authenticate(&mut self, _method: ForgeMethod) -> Authentication {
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
        if self.existing {
            return self.forge.host_login.to_owned();
        }
        format!(
            "{}='{}' {} {}",
            self.forge.home_variable,
            self.root.display(),
            self.forge.program,
            self.forge.login.join(" ")
        )
    }

    fn view(&self, id: &str) -> AccountSignInView {
        orbist_trace::skip!("Read-only projection; it carries one-time codes");
        let progress = self.progress.lock().ok();
        let (state, detail) = self
            .settled
            .clone()
            .unwrap_or((AccountSignInState::Waiting, String::new()));
        let shown = state == AccountSignInState::Waiting && !self.existing;
        AccountSignInView {
            session: id.to_owned(),
            provider: self.forge.name.to_owned(),
            account: self.identity.clone(),
            state,
            url: progress
                .as_deref()
                .and_then(|progress| progress.url.clone())
                .filter(|_| shown),
            device_code: progress
                .as_deref()
                .and_then(|progress| progress.device_code.clone())
                .filter(|_| shown),
            needs_code: false,
            detail,
            recovery: if self.installed {
                self.recovery()
            } else {
                String::new()
            },
            install: if state == AccountSignInState::Missing {
                self.forge.install.to_owned()
            } else {
                String::new()
            },
            existing: !self.existing
                && state != AccountSignInState::SignedIn
                && self.host.load(Ordering::SeqCst),
            reason: String::new(),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        orbist_trace::skip!("The close event is recorded where the session is removed");
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            worker.join().ok();
        }
    }
}

#[derive(Default)]
pub(crate) struct Forges {
    sessions: BTreeMap<String, Session>,
    next: u64,
}

impl Forges {
    pub(crate) fn start(
        &mut self,
        home: &mut Coordinator,
        data: &Path,
        programs: &Programs,
        name: &str,
        existing: bool,
        wake: Wake,
    ) -> Result<String, String> {
        let forge = forge(name)?;
        if execution::forge_identity(&Journal(home))
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err("A forge is already connected. Disconnect it first".into());
        }
        self.close(forge);
        let root = folder(data, forge);
        let installed = programs.resolve(forge.program).is_some();
        self.next += 1;
        let id = format!("forge-{}", self.next);
        let mut session = Session {
            forge,
            root,
            existing,
            installed,
            host: Arc::default(),
            progress: Arc::default(),
            cancel: Arc::default(),
            worker: None,
            identity: String::new(),
            settled: None,
        };
        orbist_trace::event!("forge.sign_in_started", "session": id, "forge": forge.name,
            "installed": installed, "existing": existing);
        if !installed {
            session.settled = Some((
                AccountSignInState::Missing,
                format!("{} is not installed on this computer", forge.program),
            ));
        } else if existing {
            session.worker = Some(adopt(&session, programs, wake)?);
        } else {
            fresh(&session.root).map_err(|error| error.to_string())?;
            probe_host(&session, programs, Arc::clone(&wake))?;
            session.worker = Some(launch(&session, programs, wake)?);
        }
        self.sessions.insert(id.clone(), session);
        Ok(id)
    }

    fn close(&mut self, forge: &Forge) {
        orbist_trace::skip!("Closes earlier sign-ins through cancel, which records each one");
        let open: Vec<String> = self
            .sessions
            .iter()
            .filter(|(_, session)| session.forge.name == forge.name)
            .map(|(id, _)| id.clone())
            .collect();
        for id in open {
            self.cancel(&id).ok();
        }
    }

    pub(crate) fn cancel(&mut self, session: &str) -> Result<(), String> {
        let held = self
            .sessions
            .remove(session)
            .ok_or("No such sign-in is open")?;
        let signed_in = matches!(held.settled, Some((AccountSignInState::SignedIn, _)));
        orbist_trace::event!("forge.sign_in_closed", "session": session, "signed_in": signed_in);
        let root = (!signed_in && !held.existing && held.installed).then(|| held.root.clone());
        drop(held);
        if let Some(root) = root {
            fs::remove_dir_all(root).ok();
        }
        Ok(())
    }

    pub(crate) fn disconnect(
        &mut self,
        home: &mut Coordinator,
        data: &Path,
        programs: &Programs,
        name: &str,
    ) -> Result<(), String> {
        let forge = forge(name)?;
        self.close(forge);
        execution::revoke_forge(&mut Journal(home)).map_err(|error| error.to_string())?;
        let root = folder(data, forge);
        let private = root.is_dir();
        orbist_trace::event!("forge.disconnected", "forge": forge.name, "private": private);
        if !private {
            return Ok(());
        }
        self.next += 1;
        let retired = root.with_file_name(format!(
            "{}.retired-{}-{}",
            forge.name,
            std::process::id(),
            self.next
        ));
        fs::rename(&root, &retired).map_err(|error| error.to_string())?;
        let logout = command(forge, programs, Some(&retired), forge.logout).ok();
        thread::spawn(move || {
            if let Some(mut logout) = logout {
                logout
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .ok();
            }
            fs::remove_dir_all(&retired).ok();
        });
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
        orbist_trace::skip!("Read-only projection of open forge sign-ins");
        self.sessions
            .iter()
            .map(|(id, session)| session.view(id))
            .collect()
    }
}

fn folder(data: &Path, forge: &Forge) -> PathBuf {
    orbist_trace::skip!("Pure path join");
    data.join("forges").join(forge.name)
}

fn fresh(root: &Path) -> io::Result<()> {
    orbist_trace::skip!("Filesystem helper; the start event records the session");
    if let Some(parent) = root.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Err(error) = fs::remove_dir_all(root)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    private_folder(root)
}

fn settle(home: &mut Coordinator, id: &str, session: &mut Session) {
    let method = if session.existing {
        ForgeMethod::Cli
    } else {
        ForgeMethod::Browser
    };
    let outcome = Scrubber::new(Vec::new())
        .map_err(|error| error.to_string())
        .map(|scrubber| execution::connect_forge(&mut Journal(home), session, &scrubber, method));
    let settled = match outcome {
        Err(reason) => (AccountSignInState::Failed, reason),
        Ok(Ok(identity)) => {
            session.identity = identity;
            (AccountSignInState::SignedIn, String::new())
        }
        Ok(Err(SignInError::Failed(reason))) => (
            AccountSignInState::Failed,
            reason
                .value()
                .as_str()
                .map_or_else(String::new, str::to_owned),
        ),
        Ok(Err(other)) => (AccountSignInState::Failed, other.to_string()),
    };
    orbist_trace::event!("forge.sign_in_settled", "session": id,
        "forge": session.forge.name, "state": settled.0);
    session.settled = Some(settled);
}

fn command(
    forge: &Forge,
    programs: &Programs,
    root: Option<&Path>,
    arguments: &[&str],
) -> io::Result<Command> {
    orbist_trace::skip!("Builds a command with private paths; callers record the outcome");
    let mut environment = match root {
        Some(root) => vec![(forge.home_variable, root.display().to_string())],
        None => std::env::var(forge.home_variable)
            .ok()
            .map_or_else(Vec::new, |value| vec![(forge.home_variable, value)]),
    };
    environment.push(("GH_BROWSER", super::NO_BROWSER.to_owned()));
    environment.push(("BROWSER", super::NO_BROWSER.to_owned()));
    NativeLaunch::vendor_cli(
        forge.program,
        arguments
            .iter()
            .map(|&argument| argument.to_owned())
            .collect(),
        environment,
        root,
    )
    .command(programs)
}

fn quiet(mut command: Command) -> Option<std::process::Output> {
    orbist_trace::skip!("Runs a vendor status check whose output is not traced");
    command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
}

fn whoami(user: Command) -> Authentication {
    orbist_trace::skip!("Reads the signed-in user name; settle records the outcome");
    match quiet(user) {
        Some(output) if output.status.success() => {
            let login = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if login.is_empty() || login.contains(char::is_whitespace) {
                Authentication::Failed("The CLI did not report the signed-in user".into())
            } else {
                Authentication::Identity(login)
            }
        }
        _ => Authentication::Failed("The CLI could not read the signed-in user".into()),
    }
}

fn finish(progress: &Mutex<Progress>, outcome: Authentication, wake: &(dyn Fn() + Send + Sync)) {
    orbist_trace::skip!("Stores the background outcome; settle records it");
    if let Ok(mut held) = progress.lock() {
        held.outcome = Some(outcome);
    }
    wake();
}

fn host_signed_in(mut status: Command) -> bool {
    orbist_trace::skip!(
        "Only the exit status matters; do not capture host credentials or wait for pipe EOF"
    );
    status
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|exit| exit.success())
}

fn probe_host(session: &Session, programs: &Programs, wake: Wake) -> Result<(), String> {
    orbist_trace::skip!("Background check of the host login; only a flag is kept");
    let status = command(session.forge, programs, None, session.forge.status)
        .map_err(|error| error.to_string())?;
    let host = Arc::clone(&session.host);
    thread::spawn(move || {
        if host_signed_in(status) {
            host.store(true, Ordering::SeqCst);
            wake();
        }
    });
    Ok(())
}

fn adopt(session: &Session, programs: &Programs, wake: Wake) -> Result<JoinHandle<()>, String> {
    orbist_trace::skip!("Background check of the explicitly chosen host login");
    let forge = session.forge;
    let status = command(forge, programs, None, forge.status).map_err(|error| error.to_string())?;
    let user = command(forge, programs, None, forge.user).map_err(|error| error.to_string())?;
    let progress = Arc::clone(&session.progress);
    let cancel = Arc::clone(&session.cancel);
    Ok(thread::spawn(move || {
        let outcome = if !host_signed_in(status) {
            Authentication::Failed(format!(
                "{} is not signed in on this computer",
                forge.program
            ))
        } else if cancel.load(Ordering::SeqCst) {
            Authentication::Cancelled
        } else {
            whoami(user)
        };
        finish(&progress, outcome, &*wake);
    }))
}

fn launch(session: &Session, programs: &Programs, wake: Wake) -> Result<JoinHandle<()>, String> {
    let forge = session.forge;
    let root = Some(session.root.as_path());
    let mut login =
        command(forge, programs, root, forge.login).map_err(|error| error.to_string())?;
    let status = command(forge, programs, root, forge.status).map_err(|error| error.to_string())?;
    let user = command(forge, programs, root, forge.user).map_err(|error| error.to_string())?;
    let (output, writer) = io::pipe().map_err(|error| error.to_string())?;
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut login, 0);
    login
        .stdin(Stdio::null())
        .stdout(writer.try_clone().map_err(|error| error.to_string())?)
        .stderr(writer);
    let child = login.spawn().map_err(|error| error.to_string())?;
    drop(login);
    orbist_trace::event!("forge.sign_in_launched", "forge": forge.name);
    let progress = Arc::clone(&session.progress);
    let (finished, read) = mpsc::channel();
    let reader_progress = Arc::clone(&progress);
    let reader_wake = Arc::clone(&wake);
    thread::spawn(move || {
        relay(output, &reader_progress, &*reader_wake);
        finished.send(()).ok();
    });
    let cancel = Arc::clone(&session.cancel);
    Ok(thread::spawn(move || {
        let outcome = match watch(
            child,
            &cancel,
            status,
            false,
            &read,
            &progress,
            String::new(),
        ) {
            Authentication::Identity(_) => whoami(user),
            other => other,
        };
        finish(&progress, outcome, &*wake);
    }))
}

pub(crate) fn github(
    data: &Path,
    programs: &Programs,
    existing: bool,
    args: &[&str],
) -> Option<String> {
    orbist_trace::skip!("Private vendor output is consumed only by delivery workers");
    let root = folder(data, &GITHUB);
    let mut cli = command(
        &GITHUB,
        programs,
        (!existing).then_some(root.as_path()),
        args,
    )
    .ok()?;
    cli.env("GH_PROMPT_DISABLED", "1")
        .env("GH_HOST", "github.com");
    let output = quiet(cli)?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests;
