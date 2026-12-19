#[cfg(unix)]
use std::os::unix::process::CommandExt as _;
#[cfg(windows)]
use std::os::windows::process::CommandExt as _;
use std::{
    env, fs,
    io::{self, Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::Context as _;

use super::link;
pub use super::link::{Found, ServiceKind};

const DESKTOP_STARTED: &str = "--desktop-started";
const PATIENCE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
const LOOPBACK: &[&str] = &["--node", "loopback", "--tailnet", "local", "--port", "0"];
const FALLBACK: &str = "fallback";
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

pub struct Launched {
    pub started: Option<u32>,
    pub fallback: Option<String>,
}

fn installed_state() -> Option<PathBuf> {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| Path::new(&home).join(".local/state")))
        .map(|base| base.join("orbist/coordinator"))
}

pub fn adopt(folder: &Path) -> io::Result<()> {
    let (old, new) = (folder.join("home.redb"), folder.join("orbist.redb"));
    if !old.exists() {
        return Ok(());
    }
    match fs::hard_link(&old, &new) {
        Ok(()) => fs::remove_file(&old),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

#[must_use]
pub fn nodes(embedded: bool, tailscale: bool) -> Vec<&'static [&'static str]> {
    if embedded {
        vec![&["--node", "embedded"], LOOPBACK]
    } else if tailscale {
        vec![&["--node", "system"], LOOPBACK]
    } else {
        vec![LOOPBACK]
    }
}

fn reason(log: &mut fs::File, from: u64) -> Option<String> {
    let mut written = String::new();
    log.seek(SeekFrom::Start(from)).ok()?;
    log.read_to_string(&mut written).ok()?;
    let mut lines = written.lines().filter(|line| !line.trim().is_empty());
    lines
        .clone()
        .find(|line| line.to_lowercase().starts_with("error"))
        .or_else(|| lines.next_back())
        .map(str::to_owned)
}

fn spawn(
    program: &Path,
    prefix: &[&str],
    folder: &Path,
    node: &[&str],
    extra: &[&str],
) -> anyhow::Result<u32> {
    let mut log = fs::File::options()
        .create(true)
        .read(true)
        .append(true)
        .open(folder.join("service.log"))?;
    let from = log.metadata()?.len();
    let mut command = Command::new(program);
    command
        .args(prefix)
        .args(node)
        .args(["--name", "This computer", "--state"])
        .arg(folder)
        .args(extra)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    let mut child = command
        .spawn()
        .with_context(|| format!("cannot start {}", program.display()))?;
    let deadline = Instant::now() + PATIENCE;
    while !link::answers(folder) {
        if let Some(status) = child.try_wait()? {
            orbist_trace::event!("service.exited", "pid": child.id(), "exit_code": status.code());
            let reason = reason(&mut log, from).unwrap_or_else(|| status.to_string());
            anyhow::bail!("{reason}");
        }
        if Instant::now() >= deadline {
            child.kill().ok();
            child.wait().ok();
            anyhow::bail!("the service did not answer");
        }
        thread::sleep(POLL);
    }
    let id = child.id();
    thread::spawn(move || child.wait());
    Ok(id)
}

fn node_label<'a>(node: &[&'a str]) -> &'a str {
    orbist_trace::skip!("This derives a label for service.started and service.start_failed");
    node.get(1).copied().unwrap_or("default")
}

pub fn launch(
    program: &Path,
    prefix: &[&str],
    folder: &Path,
    nodes: &[&[&str]],
    extra: &[&str],
) -> anyhow::Result<Launched> {
    fs::create_dir_all(folder).with_context(|| format!("cannot create {}", folder.display()))?;
    let marker = folder.join(FALLBACK);
    if link::answers(folder) {
        let fallback = fs::read_to_string(marker).ok();
        orbist_trace::event!("service.already_running", "fallback": fallback.is_some());
        return Ok(Launched {
            started: None,
            fallback,
        });
    }
    adopt(folder).context("cannot carry the saved data over")?;
    let mut failure: Option<anyhow::Error> = None;
    for node in nodes {
        match spawn(program, prefix, folder, node, extra) {
            Ok(id) => {
                let fallback = failure.map(|error| format!("{error:#}"));
                orbist_trace::event!(
                    "service.started",
                    "pid": id,
                    "node": node_label(node),
                    "fallback": fallback.is_some()
                );
                let kept = match &fallback {
                    Some(reason) => fs::write(&marker, reason),
                    None => fs::remove_file(&marker),
                };
                if let Err(error) = kept
                    && error.kind() != io::ErrorKind::NotFound
                {
                    orbist_trace::err!("Cannot note how the service started: {error}");
                }
                return Ok(Launched {
                    started: Some(id),
                    fallback,
                });
            }
            Err(error) => {
                orbist_trace::event!(
                    "service.start_failed",
                    "node": node_label(node),
                    "error": error.downcast_ref::<io::Error>().map(|e| e.kind().to_string())
                );
                orbist_trace::err!("Cannot start the service: {error:#}");
                failure.get_or_insert(error);
            }
        }
    }
    Err(failure.context("no way to start the service")?)
}

pub fn find_or_start(folder: &Path) -> anyhow::Result<Found> {
    let program = env::current_exe().context("cannot find the Orbist program")?;
    find_or_start_with(&program, folder)
}

pub fn find_or_start_with(program: &Path, folder: &Path) -> anyhow::Result<Found> {
    let debug = orbist_trace::enabled();
    let prefix = |mode| {
        let mut args = vec!["--headless"];
        if debug {
            args.push("--debug");
        }
        args.push(mode);
        if mode == "coordinator" {
            args.push(DESKTOP_STARTED);
        }
        args
    };
    if orbist_headless::joined_home(folder) {
        if let Some(directory) = installed_state()
            .filter(|host| link::answers(host) && orbist_headless::linked_to(folder, host))
        {
            orbist_trace::event!("service.attached", "mode":"linked_local");
            return Ok(Found {
                directory,
                fallback: None,
                kind: ServiceKind::External,
            });
        }
        orbist_trace::event!("service.launch", "debug": debug, "mode": "remote");
        link::stop(&link::socket_in(folder));
        launch(program, &prefix("remote"), folder, &[&[]], &[])?;
        return Ok(Found {
            directory: folder.to_owned(),
            fallback: None,
            kind: ServiceKind::Remote,
        });
    }
    let carried = folder.join("home.redb").exists() || folder.join("orbist.redb").exists();
    if !link::answers(folder)
        && !carried
        && let Some(installed) = installed_state()
        && link::answers(&installed)
    {
        orbist_trace::event!("service.attached", "mode": "installed");
        return Ok(Found {
            directory: installed,
            fallback: None,
            kind: ServiceKind::External,
        });
    }
    let embedded = folder.join("tailscale.json").exists() || env::var_os("TS_AUTH_KEY").is_some();
    orbist_trace::event!("service.launch", "debug": debug, "mode": "coordinator", "embedded": embedded);
    let launched = launch(
        program,
        &prefix("coordinator"),
        folder,
        &nodes(embedded, orbist_net::system_socket().is_some()),
        &[],
    )?;
    Ok(Found {
        directory: folder.to_owned(),
        fallback: launched.fallback,
        kind: if installed_state().as_deref() == Some(folder) {
            ServiceKind::External
        } else if launched.started.is_some() {
            ServiceKind::Started
        } else {
            ServiceKind::Existing
        },
    })
}
