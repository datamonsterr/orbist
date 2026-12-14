use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{self, Command},
    time::Duration,
};

use orbist_engine::execution::{
    HostError, Installation, Phase, ReleaseHost, UpdateError, offer_release, recover_update,
    register_install, scheduled_check, set_automatic, update_state,
};
use orbist_store::{Store, StoreError};

use crate::args::UpdateArgs;

const INSTALL: &str = "headless";

#[derive(Debug, thiserror::Error)]
pub(crate) enum CheckError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Update(#[from] UpdateError),
    #[error(transparent)]
    Journal(#[from] orbist_fleet::ReplicaError),
    #[error("the release manifest could not be fetched")]
    Unreachable,
    #[error("--update-manifest needs --update-key or ORBIST_UPDATE_KEY")]
    MissingKey,
}

#[derive(Clone)]
pub(crate) struct Restart {
    probe: Vec<String>,
    arguments: Vec<OsString>,
}

impl Restart {
    pub(crate) fn new(service_prefix: &[&str], arguments: &[OsString]) -> Self {
        Self {
            probe: service_prefix
                .iter()
                .copied()
                .chain(["--version"])
                .map(str::to_owned)
                .collect(),
            arguments: arguments.iter().skip(1).cloned().collect(),
        }
    }

    fn run(&self, program: &Path) -> io::Error {
        let mut command = Command::new(program);
        command.args(&self.arguments);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.exec()
        }
        #[cfg(not(unix))]
        {
            match command.spawn() {
                Ok(_) => process::exit(0),
                Err(error) => error,
            }
        }
    }
}

struct Updater {
    manifest: String,
    key: String,
    automatic: bool,
    journal: PathBuf,
    program: PathBuf,
    restart: Restart,
}

impl Updater {
    fn check(&self) -> Result<Option<String>, CheckError> {
        let mut journal = Store::open(&self.journal)?;
        let mut host = ReleaseHost::new(&self.program, &self.key)?;
        let probe: Vec<&str> = self.restart.probe.iter().map(String::as_str).collect();
        host.set_probe(&probe);
        register_install(
            &mut journal,
            INSTALL,
            Installation {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                ..Installation::default()
            },
        )?;
        set_automatic(&mut journal, INSTALL, self.automatic)?;
        let manifest = host.latest(&self.manifest).ok_or(CheckError::Unreachable)?;
        recover_update(&mut journal, INSTALL, &mut host)?;
        offer_release(&mut journal, INSTALL, &manifest)?;
        scheduled_check(&mut journal, INSTALL, &mut host)?;
        let state = update_state(&journal, INSTALL)?;
        println!("update {}", state.status.join(" "));
        Ok((state.phase == Phase::Admitting).then(|| state.status.join(" ")))
    }

    fn run(&self, interval: Duration) {
        loop {
            match self.check() {
                Ok(Some(_)) => {
                    println!("update installed, restarting");
                    eprintln!("restart failed: {}", self.restart.run(&self.program));
                    process::exit(1);
                }
                Ok(None) => {}
                Err(error) => eprintln!("update check: {error}"),
            }
            std::thread::sleep(interval);
        }
    }
}

pub(crate) fn schedule(
    settings: UpdateArgs,
    directory: &Path,
    restart: Restart,
) -> Result<(), CheckError> {
    let Some(manifest) = settings.manifest else {
        return Ok(());
    };
    let updater = Updater {
        manifest,
        key: settings.key.ok_or(CheckError::MissingKey)?,
        automatic: settings.automatic,
        journal: directory.join("updates.redb"),
        program: env::current_exe().map_err(|_| CheckError::Unreachable)?,
        restart,
    };
    let interval = Duration::from_secs(settings.interval.max(1));
    std::thread::spawn(move || updater.run(interval));
    Ok(())
}
