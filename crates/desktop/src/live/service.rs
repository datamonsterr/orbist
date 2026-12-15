use std::{
    env, fs, io,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::Context as _;

use super::api;

const PATIENCE: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(50);
const TAILSCALE: &str = "/var/run/tailscale/tailscaled.sock";
const LOOPBACK: &[&str] = &["--node", "loopback", "--tailnet", "local", "--port", "0"];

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
        vec![&["--node", "embedded"]]
    } else if tailscale {
        vec![&["--node", "system"], LOOPBACK]
    } else {
        vec![LOOPBACK]
    }
}

fn spawn(
    program: &Path,
    prefix: &[&str],
    folder: &Path,
    node: &[&str],
    extra: &[&str],
) -> anyhow::Result<u32> {
    let log = fs::File::options()
        .create(true)
        .append(true)
        .open(folder.join("service.log"))?;
    let mut child = Command::new(program)
        .args(prefix)
        .args(node)
        .args(["--name", "This computer", "--state"])
        .arg(folder)
        .args(extra)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .with_context(|| format!("cannot start {}", program.display()))?;
    let deadline = Instant::now() + PATIENCE;
    while !api::answers(folder) {
        if let Some(status) = child.try_wait()? {
            anyhow::bail!(
                "the service stopped with {status}; see {}",
                folder.join("service.log").display()
            );
        }
        anyhow::ensure!(Instant::now() < deadline, "the service did not answer");
        thread::sleep(POLL);
    }
    let id = child.id();
    thread::spawn(move || child.wait());
    Ok(id)
}

pub fn launch(
    program: &Path,
    prefix: &[&str],
    folder: &Path,
    nodes: &[&[&str]],
    extra: &[&str],
) -> anyhow::Result<Option<u32>> {
    fs::create_dir_all(folder).with_context(|| format!("cannot create {}", folder.display()))?;
    if api::answers(folder) {
        return Ok(None);
    }
    adopt(folder).context("cannot carry the saved data over")?;
    let mut failure = None;
    for node in nodes {
        match spawn(program, prefix, folder, node, extra) {
            Ok(id) => return Ok(Some(id)),
            Err(error) => {
                eprintln!("Cannot start the service: {error:#}");
                failure = Some(error);
            }
        }
    }
    Err(failure.context("no way to start the service")?)
}

pub fn find_or_start(folder: &Path) -> anyhow::Result<PathBuf> {
    if api::answers(folder) {
        return Ok(folder.to_owned());
    }
    let carried = folder.join("home.redb").exists() || folder.join("orbist.redb").exists();
    if !carried
        && let Some(installed) = installed_state()
        && api::answers(&installed)
    {
        return Ok(installed);
    }
    let embedded = folder.join("tailscale.json").exists() || env::var_os("TS_AUTH_KEY").is_some();
    let program = env::current_exe().context("cannot find the Orbist program")?;
    launch(
        &program,
        &["--headless", "coordinator"],
        folder,
        &nodes(embedded, Path::new(TAILSCALE).exists()),
        &[],
    )?;
    Ok(folder.to_owned())
}
