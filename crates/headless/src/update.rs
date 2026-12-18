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
    ArtifactKind, FeedError, FleetPeers, HostError, Installation, MemberStanding, Phase,
    ReleaseChannel, ReleaseHost, UpdateError, UpdateState, answer_member, check_updates,
    is_proposal, offer_release, recheck_fleet, recover_update, register_install, release_version,
    roll_fleet, scheduled_check, select_channel, set_automatic, update_state,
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
    Feed(#[from] FeedError),
    #[error(transparent)]
    Update(#[from] UpdateError),
    #[error(transparent)]
    Journal(#[from] orbist_fleet::ReplicaError),
    #[error("update requires manual recovery before startup")]
    ManualRecovery,
    #[error("the release manifest could not be fetched")]
    Unreachable,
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
    channel: ReleaseChannel,
    manifest: Option<String>,
    key: Option<String>,
    automatic: bool,
    installed: String,
    journal: PathBuf,
    program: PathBuf,
    restart: Restart,
    interval: Duration,
    gate: Mutex<()>,
    restarting: AtomicBool,
    network: std::sync::RwLock<crate::service::cloud::NetworkGate>,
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
    pub(crate) fn bind_network(&self, gate: crate::service::cloud::NetworkGate) {
        orbist_trace::skip!("Binds updater poll checks to the live NetworkMode watch gate");
        *self.network.write().unwrap_or_else(PoisonError::into_inner) = gate;
    }

    fn network_allows_fetch(&self) -> bool {
        let mode = self
            .network
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .mode();
        let allowed =
            mode.allows_network() && (mode.allows_orbist_service() || self.manifest.is_some());
        if allowed {
            orbist_trace::skip!("Update feed lookup is permitted under current NetworkMode");
        } else {
            let label = match mode {
                orbist_cloud::NetworkMode::Offline => "offline",
                orbist_cloud::NetworkMode::Privacy => "privacy",
                orbist_cloud::NetworkMode::Online => "online",
            };
            orbist_trace::event!("network.blocked", "surface": "update", "mode": label);
        }
        allowed
    }

    fn host(&self) -> Result<ReleaseHost, CheckError> {
        orbist_trace::skip!("Host configuration includes key and private executable path");
        let mut host = ReleaseHost::for_updates(&self.program, self.key.as_deref())?;
        let probe: Vec<&str> = self.restart.probe.iter().map(String::as_str).collect();
        host.set_probe(&probe);
        if self.restart.standalone {
            host.set_artifact_kind(ArtifactKind::Headless);
        }
        Ok(host)
    }

    fn open(&self, install: &str) -> Result<Store, CheckError> {
        orbist_trace::skip!("Reopen saved installation for each poll or peer request");
        let mut journal = Store::open(&self.journal)?;
        register_install(
            &mut journal,
            install,
            Installation {
                version: self.installed.clone(),
                channel: if release_version(&self.installed).is_some_and(|v| !v.pre.is_empty()) {
                    ReleaseChannel::Nightly
                } else {
                    ReleaseChannel::Stable
                },
                ..Installation::default()
            },
        )?;
        select_channel(&mut journal, install, self.channel)?;
        set_automatic(&mut journal, install, self.automatic)?;
        Ok(journal)
    }

    fn fetch(&self, install: &str, host: &mut ReleaseHost) -> Result<Store, CheckError> {
        orbist_trace::skip!("ReleaseHost records feed lookup without exposing its URL");
        if !self.network_allows_fetch() {
            return Err(CheckError::Unreachable);
        }
        let manifest = host.fetch_channel(self.channel, self.manifest.as_deref())?;
        let mut journal = self.open(install)?;
        if self.key.is_some() && !ReleaseHost::packaged(&self.program) {
            recover_update(&mut journal, install, host)?;
        }
        offer_release(&mut journal, install, &manifest)?;
        Ok(journal)
    }

    fn report(state: &UpdateState) {
        orbist_trace::event!("update.checked", "available": state.phase == Phase::Available);
        orbist_trace::out!("update {}", state.status.join(" "));
        if state.phase == Phase::Available
            && let Some(version) = state.status.get(1)
        {
            orbist_trace::out!(
                "https://github.com/orbister/orbist/releases/tag/v{}",
                version.trim_start_matches('v')
            );
        }
    }

    fn check(&self) -> Result<bool, CheckError> {
        orbist_trace::skip!("Update polling and peer requests share the traced feed lookup");
        if !self.network_allows_fetch() {
            return Err(CheckError::Unreachable);
        }
        let _held = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let mut host = self.host()?;
        let mut journal = self.fetch(INSTALL, &mut host)?;
        scheduled_check(&mut journal, INSTALL, &mut host)?;
        let state = update_state(&journal, INSTALL)?;
        Self::report(&state);
        Ok(state.phase == Phase::Admitting)
    }

    fn check_fleet<F: Follower>(&self, fleet: &Fleet<F>) -> Result<bool, CheckError> {
        orbist_trace::skip!("Update polling and peer requests share the traced feed lookup");
        if !self.network_allows_fetch() {
            return Err(CheckError::Unreachable);
        }
        let _held = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let name = fleet.name.as_str();
        let mut host = self.host()?;
        let mut journal = self.fetch(name, &mut host)?;
        check_updates(&mut journal, name)?;
        let state = update_state(&journal, name)?;
        Self::report(&state);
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
        orbist_trace::out!("rollout {}", rolled.rollout.join(", "));
        Ok(rolled.installation.version != self.installed)
    }

    pub(crate) fn answer(
        self: &Arc<Self>,
        name: &str,
        caller: &Caller,
        body: &str,
    ) -> Option<String> {
        orbist_trace::skip!("Update polling and peer requests share the traced feed lookup");
        if !self.network_allows_fetch() {
            return None;
        }
        let _held = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let mut host = self.host().ok()?;
        let mut journal = self.open(name).ok()?;
        if self.automatic && is_proposal(body) {
            host.channel_latest(self.channel, self.manifest.as_deref())?;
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
        orbist_trace::skip!("Update transitions are recorded by the updater loop");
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
                orbist_trace::out!("{line}");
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
        orbist_trace::skip!("Update polling and peer requests share the traced feed lookup");
        let _held = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let mut journal = self.open(INSTALL)?;
        let mut installed = update_state(&journal, INSTALL)?.installation.version;
        let mut failure = None;
        let version = version.strip_prefix('v').unwrap_or(version);
        if installed.strip_prefix('v').unwrap_or(&installed) != version {
            if self.automatic {
                drop(journal);
                let mut host = self.host()?;
                journal = self.fetch(INSTALL, &mut host)?;
                scheduled_check(&mut journal, INSTALL, &mut host)?;
                installed = update_state(&journal, INSTALL)?.installation.version;
                failure = (installed.strip_prefix('v').unwrap_or(&installed) != version)
                    .then(|| NOT_BROUGHT.to_owned());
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
        orbist_trace::skip!("The new process records its own start");
        orbist_trace::out!("update installed, restarting");
        orbist_trace::err!("restart failed: {}", self.restart.run(&self.program));
        process::exit(1);
    }

    fn keep(&self, check: impl Fn() -> Result<bool, CheckError>) {
        orbist_trace::skip!("Update transitions are recorded by the updater loop");
        loop {
            match check() {
                Ok(true) => self.relaunch(),
                Ok(false) => {}
                Err(error) => orbist_trace::err!("update check: {error}"),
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
    let program = env::current_exe().map_err(|_| CheckError::Unreachable)?;
    let key = settings
        .key
        .or_else(ReleaseHost::configured_key)
        .filter(|key| !key.trim().is_empty());
    let automatic = settings.automatic && key.is_some() && !ReleaseHost::packaged(&program);
    orbist_trace::event!("update.configured", "automatic": automatic);
    Ok(Some(Arc::new(Updater {
        channel: if settings.channel == "nightly" {
            ReleaseChannel::Nightly
        } else {
            ReleaseChannel::Stable
        },
        manifest: settings.manifest,
        key,
        automatic,
        installed: settings
            .installed
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned()),
        journal,
        program,
        restart,
        interval: Duration::from_secs(settings.interval.max(1)),
        gate: Mutex::new(()),
        restarting: AtomicBool::new(false),
        network: std::sync::RwLock::new(crate::service::cloud::NetworkGate::default()),
    })))
}
