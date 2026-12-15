use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use orbist_engine::execution::{
    FleetPeers, HostError, Installation, MemberStanding, Phase, ReleaseHost, UpdateError,
    answer_member, check_updates, is_proposal, offer_release, recheck_fleet, recover_update,
    register_install, roll_fleet, scheduled_check, set_automatic, update_state,
};
use orbist_fleet::{Caller, Follower, Link};
use orbist_store::{Store, StoreError};

use crate::args::UpdateArgs;

const INSTALL: &str = "headless";
const REPLY_GRACE: Duration = Duration::from_secs(1);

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

pub(crate) struct Updater {
    manifest: String,
    key: String,
    automatic: bool,
    installed: String,
    journal: PathBuf,
    program: PathBuf,
    restart: Restart,
    interval: Duration,
    gate: Mutex<()>,
    restarting: AtomicBool,
}

pub(crate) struct Fleet<F> {
    pub link: Link,
    pub name: String,
    pub members: Vec<String>,
    pub peers: Box<dyn Fn() -> Vec<F> + Send>,
}

impl Updater {
    fn host(&self) -> Result<ReleaseHost, CheckError> {
        let mut host = ReleaseHost::new(&self.program, &self.key)?;
        let probe: Vec<&str> = self.restart.probe.iter().map(String::as_str).collect();
        host.set_probe(&probe);
        Ok(host)
    }

    fn open(&self, install: &str) -> Result<Store, CheckError> {
        let mut journal = Store::open(&self.journal)?;
        register_install(
            &mut journal,
            install,
            Installation {
                version: self.installed.clone(),
                ..Installation::default()
            },
        )?;
        set_automatic(&mut journal, install, self.automatic)?;
        Ok(journal)
    }

    fn fetch(&self, install: &str, host: &mut ReleaseHost) -> Result<Store, CheckError> {
        let mut journal = self.open(install)?;
        let manifest = host.latest(&self.manifest).ok_or(CheckError::Unreachable)?;
        recover_update(&mut journal, install, host)?;
        offer_release(&mut journal, install, &manifest)?;
        Ok(journal)
    }

    fn check(&self) -> Result<bool, CheckError> {
        let _held = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let mut host = self.host()?;
        let mut journal = self.fetch(INSTALL, &mut host)?;
        scheduled_check(&mut journal, INSTALL, &mut host)?;
        let state = update_state(&journal, INSTALL)?;
        println!("update {}", state.status.join(" "));
        Ok(state.phase == Phase::Admitting)
    }

    fn check_fleet<F: Follower>(&self, fleet: &Fleet<F>) -> Result<bool, CheckError> {
        let _held = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let name = fleet.name.as_str();
        let mut host = self.host()?;
        let mut journal = self.fetch(name, &mut host)?;
        check_updates(&mut journal, name)?;
        let state = update_state(&journal, name)?;
        println!("update {}", state.status.join(" "));
        let (authority, voters) = {
            let replica = fleet.link.lock();
            let topology = replica.topology();
            let voters: Vec<String> = topology
                .data_voters
                .iter()
                .chain(&topology.witness)
                .cloned()
                .collect();
            (replica.authority(), voters)
        };
        let Some(generation) = authority.filter(|_| self.automatic) else {
            return Ok(false);
        };
        let appointed = fleet.members.iter().all(|member| voters.contains(member));
        let mut peers = FleetPeers::new(name, voters, (fleet.peers)());
        recheck_fleet(&mut journal, name, &mut peers)?;
        if state.phase != Phase::Available || !appointed {
            return Ok(false);
        }
        let members = &fleet.members;
        roll_fleet(
            &mut journal,
            name,
            members,
            generation,
            &mut host,
            &mut peers,
        )?;
        let rolled = update_state(&journal, name)?;
        println!("rollout {}", rolled.rollout.join(", "));
        Ok(rolled.installation.version != self.installed)
    }

    pub(crate) fn answer(
        self: &Arc<Self>,
        name: &str,
        caller: &Caller,
        body: &str,
    ) -> Option<String> {
        let _held = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let mut host = self.host().ok()?;
        let mut journal = self.open(name).ok()?;
        if is_proposal(body) {
            host.latest(&self.manifest)?;
        }
        let standing = MemberStanding {
            opted_in: self.automatic,
            restarting: self.restarting.load(Ordering::SeqCst),
        };
        let answer = answer_member(&mut journal, name, caller, standing, &mut host, body);
        let installed = update_state(&journal, name).ok()?.installation.version;
        if installed != self.installed && !self.restarting.swap(true, Ordering::SeqCst) {
            let updater = Arc::clone(self);
            std::thread::spawn(move || {
                std::thread::sleep(REPLY_GRACE);
                updater.relaunch();
            });
        }
        answer
    }

    fn relaunch(&self) -> ! {
        println!("update installed, restarting");
        eprintln!("restart failed: {}", self.restart.run(&self.program));
        process::exit(1);
    }

    fn keep(&self, check: impl Fn() -> Result<bool, CheckError>) {
        loop {
            match check() {
                Ok(true) => self.relaunch(),
                Ok(false) => {}
                Err(error) => eprintln!("update check: {error}"),
            }
            std::thread::sleep(self.interval);
        }
    }

    pub(crate) fn schedule(self: Arc<Self>) {
        std::thread::spawn(move || self.keep(|| self.check()));
    }

    pub(crate) fn schedule_fleet<F: Follower + 'static>(self: Arc<Self>, fleet: Fleet<F>) {
        std::thread::spawn(move || self.keep(|| self.check_fleet(&fleet)));
    }
}

pub(crate) fn configure(
    settings: UpdateArgs,
    directory: &Path,
    restart: Restart,
) -> Result<Option<Arc<Updater>>, CheckError> {
    let Some(manifest) = settings.manifest else {
        return Ok(None);
    };
    Ok(Some(Arc::new(Updater {
        manifest,
        key: settings.key.ok_or(CheckError::MissingKey)?,
        automatic: settings.automatic,
        installed: settings
            .installed
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned()),
        journal: directory.join("updates.redb"),
        program: env::current_exe().map_err(|_| CheckError::Unreachable)?,
        restart,
        interval: Duration::from_secs(settings.interval.max(1)),
        gate: Mutex::new(()),
        restarting: AtomicBool::new(false),
    })))
}
