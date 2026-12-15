use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use orbist_engine::execution::{
    ArtifactKind, FleetPeers, HostError, Installation, MemberStanding, Phase, ReleaseHost,
    UpdateError, UpdateState, answer_member, check_updates, is_proposal, offer_release,
    recheck_fleet, recover_update, register_install, roll_fleet, scheduled_check, set_automatic,
    update_state,
};
use orbist_fleet::{Caller, ControlState, Coordinator, Follower, Link, ReplicaError};
use orbist_store::{Store, StoreError};

use crate::args::UpdateArgs;

const INSTALL: &str = "headless";
const REPLY_GRACE: Duration = Duration::from_secs(1);
const ASK_WORKERS_AT_MOST_EVERY: Duration = Duration::from_secs(300);
const NOT_AUTOMATIC: &str = "updates are not automatic on this computer";
const NOT_BROUGHT: &str = "the release feed did not bring this computer to that version";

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
    #[error("update requires manual recovery before startup")]
    ManualRecovery,
    #[error("the release manifest could not be fetched")]
    Unreachable,
    #[error("--update-manifest needs --update-key or ORBIST_UPDATE_KEY")]
    MissingKey,
}

#[derive(Clone)]
pub(crate) struct Restart {
    standalone: bool,
    probe: Vec<String>,
    arguments: Vec<OsString>,
}

impl Restart {
    pub(crate) fn new(service_prefix: &[&str], arguments: &[OsString], standalone: bool) -> Self {
        Self {
            standalone,
            probe: service_prefix
                .iter()
                .copied()
                .chain(["--version"])
                .map(str::to_owned)
                .collect(),
            arguments: service_prefix
                .iter()
                .map(OsString::from)
                .chain(arguments.iter().skip(1).cloned())
                .collect(),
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

#[derive(Default)]
pub(crate) struct Workers {
    asked: Option<Instant>,
    told: BTreeMap<String, ControlState>,
}

pub(crate) struct Followed {
    pub failure: Option<String>,
    pub restart: bool,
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
        if self.restart.standalone {
            host.set_artifact_kind(ArtifactKind::Headless);
        }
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

    pub(crate) fn lead_workers(
        &self,
        coordinator: &mut Coordinator,
        workers: &mut Workers,
    ) -> Result<(), ReplicaError> {
        if !self.automatic {
            return Ok(());
        }
        let version = self.installed.as_str();
        coordinator.require_worker_version(version)?;
        for worker in coordinator.worker_versions(version)? {
            let line = match &worker.state {
                ControlState::Done => format!("worker {} matches {version}", worker.name),
                ControlState::Failed(reason) => {
                    format!("worker {}: {reason}, manual upgrade", worker.name)
                }
                ControlState::Waiting | ControlState::Sent => continue,
            };
            if workers.told.get(&worker.name) != Some(&worker.state) {
                println!("{line}");
                workers.told.insert(worker.name, worker.state);
            }
        }
        let every = self.interval.min(ASK_WORKERS_AT_MOST_EVERY);
        if workers.asked.is_none_or(|asked| asked.elapsed() >= every) {
            coordinator.ask_workers_again(version)?;
            workers.asked = Some(Instant::now());
        }
        Ok(())
    }

    fn bring_to(&self, version: &str) -> Result<Followed, CheckError> {
        let _held = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let mut journal = self.open(INSTALL)?;
        let mut installed = update_state(&journal, INSTALL)?.installation.version;
        let mut failure = None;
        if installed != version {
            if self.automatic {
                drop(journal);
                let mut host = self.host()?;
                journal = self.fetch(INSTALL, &mut host)?;
                scheduled_check(&mut journal, INSTALL, &mut host)?;
                installed = update_state(&journal, INSTALL)?.installation.version;
                failure = (installed != version).then(|| NOT_BROUGHT.to_owned());
            } else {
                failure = Some(NOT_AUTOMATIC.to_owned());
            }
        }
        Ok(Followed {
            failure,
            restart: installed != self.installed,
        })
    }

    pub(crate) fn follow_version(&self, version: &str) -> Followed {
        self.bring_to(version).unwrap_or_else(|error| Followed {
            failure: Some(error.to_string()),
            restart: false,
        })
    }

    pub(crate) fn relaunch(&self) -> ! {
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

pub(crate) fn follow_without_feed(version: &str) -> Followed {
    Followed {
        failure: (version != env!("CARGO_PKG_VERSION"))
            .then(|| "this computer has no release feed".to_owned()),
        restart: false,
    }
}

pub(crate) fn configure(
    settings: UpdateArgs,
    directory: &Path,
    restart: Restart,
) -> Result<Option<Arc<Updater>>, CheckError> {
    let journal = directory.join("updates.redb");
    if journal.try_exists().map_err(StoreError::from)?
        && UpdateState::needs_manual_recovery(&Store::open(&journal)?)?
    {
        return Err(CheckError::ManualRecovery);
    }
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
        journal,
        program: env::current_exe().map_err(|_| CheckError::Unreachable)?,
        restart,
        interval: Duration::from_secs(settings.interval.max(1)),
        gate: Mutex::new(()),
        restarting: AtomicBool::new(false),
    })))
}
