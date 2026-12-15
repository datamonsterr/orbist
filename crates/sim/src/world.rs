use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::execution::{Custodian, Judge, Telemetry};
use orbist_engine::execution::{Need, RefreshAttempt};
use orbist_fleet::{
    Fence, HomeMove, Link, MoveStep, Project, Relay, Remote, Replica, Replicated, Topology,
    Watchdog,
};
use orbist_net::{MemoryNetwork, MemoryTransport, Transport};
use orbist_protocol::{NodeKey, PeerIdentity, Role, TailnetId, TaskOrder};
use orbist_store::Store;
use secrecy::SecretString;

use crate::journey::{
    Unsupported,
    execution::Service,
    fixes::Fixes,
    operations::Operations,
    recovery::Checkpoints,
    settings::{Machine, Settings},
    steering::Unsent,
};

pub(crate) const SECRET: &str = "secret";
pub(crate) const FAILED: Unsupported = Unsupported("simulated operation failed");

pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new() -> Result<Self, Unsupported> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = env::temp_dir().join(format!(
            "orbist-sim-{}-{}",
            process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).map_err(|_| FAILED)?;
        Ok(Self(path))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _best_effort = fs::remove_dir_all(&self.0).is_ok();
    }
}

const INCOMING: &str = "incoming";
pub(crate) const MOVE: &str = "move";
const REPLICATION_PORT: u16 = 4101;
const REPLICATION_DEADLINE: Duration = Duration::from_secs(2);

pub(crate) type Follower = Remote<MemoryTransport>;

struct Holder {
    link: Link,
    watch: Watchdog,
    transport: Arc<MemoryTransport>,
    directory: Scratch,
}

#[derive(Default)]
pub(crate) struct World {
    pub(crate) home: String,
    down: BTreeSet<String>,
    cuts: BTreeSet<(String, String)>,
    replicas: BTreeMap<String, Holder>,
    network: MemoryNetwork,
    relay: Option<Relay>,
    projects: Vec<String>,
    pub(crate) checkpoints: Checkpoints,
    pub(crate) service: Service,
    pub(crate) gated: BTreeSet<String>,
    pub(crate) unverifiable: BTreeSet<String>,
    pub(crate) faults: BTreeMap<String, String>,
    pub(crate) custodian: Custodian,
    pub(crate) small: SmallModel,
    pub(crate) peaks: BTreeMap<(String, String), u64>,
    pub(crate) readings: BTreeMap<String, Telemetry>,
    pub(crate) folders: BTreeMap<String, Scratch>,
    pub(crate) openers: BTreeSet<String>,
    pub(crate) transfers: BTreeMap<String, (String, String)>,
    pub(crate) viewed: BTreeMap<(String, String), String>,
    pub(crate) batch: Vec<String>,
    pub(crate) outbox: BTreeMap<(String, String), (String, String)>,
    pub(crate) changes: std::collections::BTreeMap<String, String>,
    pub(crate) releases: std::collections::BTreeMap<String, (String, String)>,
    pub(crate) adapter_launches: Vec<orbist_engine::execution::Binding>,
    pub(crate) interrupted: std::collections::BTreeSet<String>,
    pub(crate) waiting: Vec<(String, Option<String>)>,
    pub(crate) typed: BTreeMap<String, Vec<String>>,
    pub(crate) now: u64,
    pub(crate) settings: Settings,
    pub(crate) orders: Vec<(String, TaskOrder)>,
    pub(crate) fixes: Fixes,
    pub(crate) browsing: BTreeSet<(String, String)>,
    pub(crate) needs: BTreeMap<String, Vec<Need>>,
    pub(crate) signed_in: BTreeSet<(String, String)>,
    pub(crate) supervised: bool,
    pub(crate) rigs: BTreeMap<String, crate::journey::updates::Rig>,
    pub(crate) disks: BTreeMap<String, crate::journey::updates::Disk>,
    pub(crate) over_budget: BTreeMap<String, Vec<String>>,
    pub(crate) refreshes: Vec<RefreshAttempt>,
    pub(crate) fixtures: BTreeSet<(String, String)>,
    pub(crate) shared: BTreeMap<String, Vec<String>>,
    pub(crate) crashes_in_recovery: bool,
    pub(crate) answers: BTreeMap<(String, String), String>,
    pub(crate) accounts: BTreeSet<String>,
    pub(crate) charged: BTreeMap<String, (String, String)>,
    pub(crate) opened: BTreeMap<String, NavigationTarget>,
    pub(crate) bound: BTreeMap<String, String>,
    pub(crate) payloads: BTreeMap<String, Vec<String>>,
    pub(crate) log: Vec<String>,
    pub(crate) peers: BTreeMap<String, PeerIdentity>,
    pub(crate) turns: BTreeMap<String, String>,
    pub(crate) assigned: BTreeMap<String, String>,
    pub(crate) unsent: Vec<Unsent>,
    pub(crate) operations: Operations,
    pub(crate) prompts: Vec<String>,
    pub(crate) machines: BTreeMap<String, Machine>,
    pub(crate) refusals: BTreeMap<String, Vec<String>>,
    pub(crate) results: BTreeMap<String, Vec<String>>,
    pub(crate) fence: Option<Fence>,
    pub(crate) promotion: Vec<String>,
    pub(crate) peak_writers: usize,
    pub(crate) excluded: BTreeSet<String>,
    pub(crate) copies: BTreeMap<String, crate::journey::copies::Shelf>,
    pub(crate) transit: BTreeMap<String, String>,
    pub(crate) lost: Option<String>,
    pub(crate) claims: BTreeSet<String>,
    pub(crate) held_claims: Vec<String>,
    pub(crate) chosen: Option<String>,
    pub(crate) crash_point: Option<(String, String)>,
    pub(crate) receipt: Option<orbist_fleet::Request>,
    pub(crate) authority_events: Vec<String>,
    pub(crate) devices: crate::journey::devices::State,
    pub(crate) views: crate::journey::viewers::State,
}

#[derive(Default)]
pub(crate) struct SmallModel {
    pub(crate) preference: Option<String>,
    pub(crate) asked: u32,
}

impl Judge for SmallModel {
    fn choose(&mut self, _subject: &str, choices: &[&str]) -> Option<String> {
        self.asked += 1;
        self.preference
            .clone()
            .or_else(|| choices.first().map(|choice| (*choice).to_owned()))
    }
}

fn pair(first: &str, second: &str) -> (String, String) {
    let mut names = [first.to_owned(), second.to_owned()];
    names.sort();
    let [low, high] = names;
    (low, high)
}

impl World {
    pub(crate) fn new(home: &str, network: MemoryNetwork) -> Self {
        let mut world = Self {
            home: home.to_owned(),
            network,
            relay: Relay::start().ok(),
            peak_writers: 1,
            ..Self::default()
        };
        world
            .custodian
            .hold(SECRET, SecretString::from("sim-secret".to_owned()));
        if let Ok(holder) = world.open(home) {
            world.replicas.insert(home.to_owned(), holder);
        }
        world
    }

    pub(crate) fn home_journal(&self) -> Option<Replicated<Follower>> {
        self.journal(&self.home).ok()
    }

    pub(crate) fn set_running(&mut self, name: &str, running: bool) {
        if running {
            self.down.remove(name);
        } else {
            self.down.insert(name.to_owned());
        }
    }

    pub(crate) fn set_connected(&mut self, first: &str, second: &str, connected: bool) {
        if connected {
            self.cuts.remove(&pair(first, second));
        } else {
            self.cuts.insert(pair(first, second));
        }
    }

    pub(crate) fn running(&self, name: &str) -> bool {
        !self.down.contains(name)
    }

    pub(crate) fn connected(&self, first: &str, second: &str) -> bool {
        !self.cuts.contains(&pair(first, second))
    }

    fn open(&self, name: &str) -> Result<Holder, Unsupported> {
        let directory = Scratch::new()?;
        let store = Store::open(&directory.path().join("orbist.redb")).map_err(|_| FAILED)?;
        let topology = Topology {
            data_voters: vec![self.home.clone()],
            witness: None,
        };
        let link = Link::new(Replica::open(name, store, topology).map_err(|_| FAILED)?);
        link.lock()
            .accept_moves_into(directory.path().join(INCOMING));
        let host = u8::try_from(self.replicas.len() + 1).map_err(|_| FAILED)?;
        let identity = PeerIdentity {
            node_key: NodeKey(format!("node-{name}")),
            tailnet_id: TailnetId("team".to_owned()),
            device_name: name.to_owned(),
        };
        let address = SocketAddr::from(([100, 64, 1, host], REPLICATION_PORT));
        let transport = Arc::new(self.network.bind(identity, address));
        self.relay
            .as_ref()
            .ok_or(FAILED)?
            .serve(Arc::clone(&transport), link.clone(), |_| true);
        Ok(Holder {
            link,
            watch: Watchdog::default(),
            transport,
            directory,
        })
    }

    pub(crate) fn enlist(&mut self, name: &str, role: Role) -> Result<bool, Unsupported> {
        if !matches!(role, Role::Standby | Role::Witness) {
            return Ok(false);
        }
        let holder = self.open(name)?;
        self.replicas.insert(name.to_owned(), holder);
        let home = self.replica(&self.home)?;
        let mut peers = self.peers(&self.home);
        let joined = if role == Role::Witness {
            home.lock().appoint_witness(name, &mut peers)
        } else {
            home.lock().readmit(name, &mut peers)
        };
        joined.map_err(|_| FAILED)?;
        Ok(true)
    }

    pub(crate) fn replica(&self, name: &str) -> Result<Link, Unsupported> {
        self.replicas
            .get(name)
            .map(|holder| holder.link.clone())
            .ok_or(Unsupported("device holds no replica"))
    }

    pub(crate) fn follower(&self, viewer: &str, name: &str) -> Result<Follower, Unsupported> {
        let local = self.replicas.get(viewer).ok_or(FAILED)?;
        let remote = self.replicas.get(name).ok_or(FAILED)?;
        Ok(Remote::new(
            self.relay.clone().ok_or(FAILED)?,
            Arc::clone(&local.transport),
            name,
            remote.transport.local_address(),
            REPLICATION_DEADLINE,
        )
        .expecting(NodeKey(format!("node-{name}"))))
    }

    pub(crate) fn peers(&self, viewer: &str) -> Vec<Follower> {
        self.replicas
            .keys()
            .filter(|name| name.as_str() != viewer && !self.excluded.contains(*name))
            .filter_map(|name| self.follower(viewer, name).ok())
            .collect()
    }

    pub(crate) fn tick(&mut self, elapsed: Duration) {
        let names: Vec<String> = self.replicas.keys().cloned().collect();
        for name in names {
            if !self.running(&name) {
                continue;
            }
            let mut peers = self.peers(&name);
            if let Some(holder) = self.replicas.get_mut(&name) {
                let _unavailable = holder
                    .watch
                    .tick(&holder.link, &mut peers, elapsed)
                    .is_err();
            }
        }
        self.count_writers();
    }

    pub(crate) fn deposed(&self, device: &str) -> bool {
        self.replica(device)
            .is_ok_and(|replica| replica.lock().authority().is_none())
    }

    pub(crate) fn start_move(&mut self, target: &str) -> Result<HomeMove, Unsupported> {
        let home = self.writer(&self.home)?;
        let mut journal = self.journal(&home)?;
        HomeMove::start(&mut journal, MOVE, &home, target).map_err(|_| FAILED)
    }

    pub(crate) fn home_move(&self, viewer: &str) -> Result<HomeMove, Unsupported> {
        HomeMove::load(&self.journal(viewer)?, MOVE)
            .map_err(|_| FAILED)?
            .ok_or(Unsupported("no home move"))
    }

    pub(crate) fn drive_move(
        &mut self,
        until: impl Fn(&HomeMove) -> bool,
    ) -> Result<HomeMove, Unsupported> {
        let mut moving = self.home_move(&self.home)?;
        let mut journal = self.journal(&moving.source)?;
        let mut target = self.follower(&moving.source, &moving.target)?;
        let projects: Vec<Project> = self
            .folders
            .get(&moving.source)
            .map(|folder| Project {
                name: "home".to_owned(),
                root: folder.path().to_owned(),
            })
            .into_iter()
            .collect();
        while !until(&moving) && !self.deposed(&moving.source) {
            let before = moving.step;
            moving
                .drive(&mut journal, &mut target, &projects, self.now)
                .map_err(|_| FAILED)?;
            if before == MoveStep::FinalCopy {
                self.authority_events.push("replicate".to_owned());
            }
        }
        Ok(moving)
    }

    pub(crate) fn hand_off_home(&mut self, target: &str) -> Result<(), Unsupported> {
        let source = self.start_move(target)?.source;
        self.authority_events.push("quiesce".to_owned());
        self.drive_move(|_| false)?;
        self.authority_events.push(format!("fence:{source}"));
        self.activate_home(target)
    }

    pub(crate) fn activate_home(&mut self, target: &str) -> Result<(), Unsupported> {
        let mut journal = self.journal(target)?;
        self.home_move(target)?
            .finish(&mut journal)
            .map_err(|_| FAILED)?;
        self.authority_events.push(format!("activate:{target}"));
        self.arrive(target)?;
        self.count_writers();
        Ok(())
    }

    fn arrive(&mut self, target: &str) -> Result<(), Unsupported> {
        let incoming = self
            .replicas
            .get(target)
            .ok_or(FAILED)?
            .directory
            .path()
            .join(INCOMING)
            .join(MOVE)
            .join("home");
        if !incoming.exists() {
            return Ok(());
        }
        let folder = Scratch::new()?;
        for entry in fs::read_dir(incoming).map_err(|_| FAILED)? {
            let entry = entry.map_err(|_| FAILED)?;
            fs::copy(entry.path(), folder.path().join(entry.file_name())).map_err(|_| FAILED)?;
        }
        self.folders.insert(target.to_owned(), folder);
        Ok(())
    }

    pub(crate) fn voters(&self) -> usize {
        self.replicas.len()
    }

    pub(crate) fn writers(&self, viewer: &str) -> Vec<String> {
        self.replicas
            .iter()
            .filter(|(name, holder)| {
                self.running(name)
                    && self.connected(name, viewer)
                    && holder.link.lock().authority().is_some()
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub(crate) fn count_writers(&mut self) {
        let writers = self.writers(&self.home).len();
        self.peak_writers = self.peak_writers.max(writers);
    }

    pub(crate) fn writer(&self, viewer: &str) -> Result<String, Unsupported> {
        self.writers(viewer)
            .into_iter()
            .max_by_key(|name| self.replica(name).map(|link| link.lock().generation()).ok())
            .or_else(|| self.writers(&self.home).into_iter().next())
            .ok_or(Unsupported("no writer"))
    }

    pub(crate) fn journal(&self, viewer: &str) -> Result<Replicated<Follower>, Unsupported> {
        if let Ok(replica) = self.replica(viewer)
            && replica.lock().topology().witness.as_deref() == Some(viewer)
        {
            return Ok(Replicated::new(replica, Vec::new()));
        }
        let writer = self.writer(viewer)?;
        Ok(Replicated::new(self.replica(&writer)?, self.peers(&writer)))
    }

    pub(crate) fn replicate(&mut self) {
        let Ok(writer) = self.writer(&self.home) else {
            return;
        };
        if !self.running(&writer) {
            return;
        }
        if let Ok(leader) = self.replica(&writer) {
            let _not_leading = leader.lock().replicate(&mut self.peers(&writer)).is_err();
        }
    }

    pub(crate) fn serve_again(
        &mut self,
        name: &str,
        identity: PeerIdentity,
        link: Option<Link>,
    ) -> Result<(), Unsupported> {
        let relay = self.relay.clone().ok_or(FAILED)?;
        let holder = self.replicas.get_mut(name).ok_or(FAILED)?;
        let address = holder.transport.local_address();
        holder.transport = Arc::new(self.network.bind(identity, address));
        if let Some(link) = link {
            holder.link = link;
        }
        relay.serve(Arc::clone(&holder.transport), holder.link.clone(), |_| true);
        Ok(())
    }

    pub(crate) fn replica_directory(&self, name: &str) -> Result<PathBuf, Unsupported> {
        self.replicas
            .get(name)
            .map(|holder| holder.directory.path().to_owned())
            .ok_or(Unsupported("device holds no replica"))
    }

    pub(crate) fn quorate(&self, device: &str) -> bool {
        let reachable = self
            .replicas
            .keys()
            .filter(|name| self.running(name) && self.connected(name, device))
            .count();
        reachable * 2 > self.replicas.len()
    }

    pub(crate) fn target(&self, name: &str) -> NavigationTarget {
        if name == "global" {
            return NavigationTarget::Global;
        }
        let index = self
            .projects
            .iter()
            .position(|known| known == name)
            .unwrap_or(self.projects.len());
        NavigationTarget::Project(ProjectId(index as u64))
    }

    pub(crate) fn name(&self, target: NavigationTarget) -> String {
        match target {
            NavigationTarget::Global => "global".to_owned(),
            NavigationTarget::Project(project) => usize::try_from(project.0)
                .ok()
                .and_then(|index| self.projects.get(index))
                .cloned()
                .unwrap_or_default(),
        }
    }

    pub(crate) fn is_project(&self, subject: &str) -> bool {
        self.projects.iter().any(|known| known == subject)
    }

    pub(crate) fn order(&self, device: &str, task: &str) -> Option<&TaskOrder> {
        self.orders
            .iter()
            .find(|(worker, order)| worker == device && order.attempt.task_id.0 == task)
            .map(|(_, order)| order)
    }

    pub(crate) fn open_project(&mut self, name: &str) -> NavigationTarget {
        if name != "global" && !self.projects.iter().any(|known| known == name) {
            self.projects.push(name.to_owned());
        }
        self.target(name)
    }
}
