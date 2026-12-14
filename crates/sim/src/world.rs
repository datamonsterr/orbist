use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
};

use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::execution::Need;
use orbist_engine::execution::{Custodian, Judge, Telemetry};
use orbist_fleet::{Fence, Link, Replica, Replicated, Topology};
use orbist_protocol::{PeerIdentity, Role, TaskOrder};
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

struct Holder {
    link: Link,
    _directory: Scratch,
}

#[derive(Default)]
pub(crate) struct World {
    pub(crate) home: String,
    down: BTreeSet<String>,
    cuts: BTreeSet<(String, String)>,
    replicas: BTreeMap<String, Holder>,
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
    pub(crate) outbox: std::collections::BTreeMap<String, (String, String, String)>,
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

fn open(name: &str, home: &str) -> Result<Holder, Unsupported> {
    let directory = Scratch::new()?;
    let store = Store::open(&directory.path().join("orbist.redb")).map_err(|_| FAILED)?;
    let topology = Topology {
        data_voters: vec![home.to_owned()],
        witness: None,
    };
    let replica = Replica::open(name, store, topology).map_err(|_| FAILED)?;
    Ok(Holder {
        link: Link::new(replica),
        _directory: directory,
    })
}

impl World {
    pub(crate) fn new(home: &str) -> Self {
        let mut world = Self {
            home: home.to_owned(),
            peak_writers: 1,
            ..Self::default()
        };
        world
            .custodian
            .hold(SECRET, SecretString::from("sim-secret".to_owned()));
        if let Ok(holder) = open(home, home) {
            world.replicas.insert(home.to_owned(), holder);
        }
        world
    }

    pub(crate) fn home_journal(&self) -> Option<Replicated> {
        self.journal(&self.home).ok()
    }

    pub(crate) fn set_running(&mut self, name: &str, running: bool) {
        if running {
            self.down.remove(name);
        } else {
            self.down.insert(name.to_owned());
        }
        self.refresh(&self.home);
    }

    pub(crate) fn set_connected(&mut self, first: &str, second: &str, connected: bool) {
        if connected {
            self.cuts.remove(&pair(first, second));
        } else {
            self.cuts.insert(pair(first, second));
        }
        self.refresh(&self.home);
    }

    pub(crate) fn running(&self, name: &str) -> bool {
        !self.down.contains(name)
    }

    pub(crate) fn connected(&self, first: &str, second: &str) -> bool {
        !self.cuts.contains(&pair(first, second))
    }

    pub(crate) fn refresh(&self, viewer: &str) {
        for (name, holder) in &self.replicas {
            if self.running(name) && self.connected(name, viewer) {
                holder.link.restore();
            } else {
                holder.link.sever();
            }
        }
    }

    pub(crate) fn enlist(&mut self, name: &str, role: Role) -> Result<bool, Unsupported> {
        if !matches!(role, Role::Standby | Role::Witness) {
            return Ok(false);
        }
        let holder = open(name, &self.home)?;
        self.replicas.insert(name.to_owned(), holder);
        self.refresh(&self.home);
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

    pub(crate) fn peers(&self, name: &str) -> Vec<Link> {
        self.replicas
            .iter()
            .filter(|(peer, _)| *peer != name)
            .map(|(_, holder)| holder.link.clone())
            .collect()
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

    pub(crate) fn journal(&self, viewer: &str) -> Result<Replicated, Unsupported> {
        let writer = self.writer(viewer)?;
        self.refresh(&writer);
        Ok(Replicated::new(self.replica(&writer)?, self.peers(&writer)))
    }

    pub(crate) fn replicate(&mut self) {
        if !self.running(&self.home) {
            return;
        }
        self.refresh(&self.home);
        if let Ok(home) = self.replica(&self.home) {
            let _not_leading = home.lock().replicate(&mut self.peers(&self.home)).is_err();
        }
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
