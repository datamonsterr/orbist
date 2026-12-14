use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::atomic::{AtomicU64, Ordering},
};

use orbist_fleet::{
    AttemptId, Checkpoint, Fence, Link, Replica, ReplicaError, Takeover, Topology, TurnEvidence,
    capture, restore,
};
use orbist_store::Store;

use crate::journey::{Action, Record, Unsupported};

const FAILED: Unsupported = Unsupported("simulated operation failed");
const ATTEMPT: &str = "workspace";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, Unsupported> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = env::temp_dir().join(format!(
            "orbist-sim-{}-{}",
            process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).map_err(|_| FAILED)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _best_effort = fs::remove_dir_all(&self.0).is_ok();
    }
}

struct Workspace {
    directory: Scratch,
    repository: bool,
    captures: u64,
}

struct Copy {
    store: Store,
    _directory: Scratch,
}

#[derive(Default)]
pub(crate) struct World {
    down: BTreeSet<String>,
    cuts: BTreeSet<(String, String)>,
    workspaces: BTreeMap<String, Workspace>,
    restored: BTreeMap<String, Scratch>,
    copy: Option<Copy>,
    transfers: Vec<String>,
    replicas: BTreeMap<String, (Link, Scratch)>,
    home: String,
    standbys: Vec<String>,
    fence: Option<Fence>,
    promotion: Vec<String>,
    peak_writers: usize,
}

fn pair(first: &str, second: &str) -> (String, String) {
    let mut names = [first.to_owned(), second.to_owned()];
    names.sort();
    let [low, high] = names;
    (low, high)
}

impl World {
    pub(crate) fn new(home: &str) -> Self {
        Self {
            home: home.to_owned(),
            ..Self::default()
        }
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

    pub(crate) fn enlist_standby(&mut self, name: &str) -> Result<(), Unsupported> {
        self.standbys.push(name.to_owned());
        let topology = Topology {
            data_voters: std::iter::once(&self.home)
                .chain(&self.standbys)
                .cloned()
                .collect(),
            witness: None,
        };
        self.replicas.clear();
        for node in &topology.data_voters {
            let directory = Scratch::new()?;
            let store = Store::open(&directory.path().join("orbist.redb")).map_err(|_| FAILED)?;
            let replica = Replica::open(node, store, topology.clone()).map_err(|_| FAILED)?;
            self.replicas
                .insert(node.clone(), (Link::new(replica), directory));
        }
        self.count_writers();
        Ok(())
    }

    fn writers(&self, viewer: &str) -> Vec<String> {
        self.replicas
            .iter()
            .filter(|(name, (link, _))| {
                !self.down.contains(*name)
                    && !self.cuts.contains(&pair(name, viewer))
                    && link.lock().authority().is_some()
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn count_writers(&mut self) {
        let writers = self.writers(&self.home).len();
        self.peak_writers = self.peak_writers.max(writers);
    }

    fn replica(&self, name: &str) -> Result<Link, Unsupported> {
        self.replicas
            .get(name)
            .map(|(link, _)| link.clone())
            .ok_or(Unsupported("device holds no replica"))
    }

    fn workspace(&self, device: &str) -> Result<&Workspace, Unsupported> {
        self.workspaces
            .get(device)
            .ok_or(Unsupported("no workspace"))
    }

    fn path(&self, device: &str, name: &str) -> Result<PathBuf, Unsupported> {
        Ok(self.workspace(device)?.directory.path().join(name))
    }

    pub(crate) fn act(&mut self, device: &str, action: Action<'_>) -> Result<(), Unsupported> {
        match action {
            Action::Workspace(kind, _) => self.create_workspace(device, kind == "git"),
            Action::Edit(name, content) => {
                fs::write(self.path(device, name)?, content).map_err(|_| FAILED)
            }
            Action::Delete(name) => fs::remove_file(self.path(device, name)?).map_err(|_| FAILED),
            Action::Rename(from, to) => {
                fs::rename(self.path(device, from)?, self.path(device, to)?).map_err(|_| FAILED)
            }
            Action::Stage(name) => git(
                self.workspace(device)?.directory.path(),
                &["add", "--", name],
            )
            .map(drop),
            Action::Commit(message) => {
                let directory = self.workspace(device)?.directory.path();
                git(directory, &["add", "-A"])?;
                git(directory, &["commit", "-qm", message]).map(drop)
            }
            Action::Checkpoint(_) => self.checkpoint(device),
            Action::Restore(_) => self.restore(device),
            Action::Fault("lose fence ack") => Ok(()),
            Action::Fence(prior) => self.fence_off(device, prior),
            Action::ManualRecovery(proof) => self.recover(device, proof == "confirmed"),
            _ => Err(Unsupported("action")),
        }
    }

    pub(crate) fn history(
        &self,
        device: &str,
        record: Record<'_>,
    ) -> Result<Vec<String>, Unsupported> {
        match record {
            Record::File(name) => {
                let directory = self.restored.get(device).ok_or(Unsupported("no copy"))?;
                Ok(fs::read_to_string(directory.path().join(name))
                    .ok()
                    .into_iter()
                    .collect())
            }
            Record::Staged => {
                let directory = self.restored.get(device).ok_or(Unsupported("no copy"))?;
                Ok(git(directory.path(), &["diff", "--cached", "--name-only"])?
                    .lines()
                    .map(str::to_owned)
                    .collect())
            }
            Record::Transfer => Ok(self.transfers.clone()),
            Record::Writers if !self.replicas.is_empty() => Ok(self.writers(device)),
            Record::PeakWriters if !self.replicas.is_empty() => {
                Ok(vec![self.peak_writers.to_string()])
            }
            Record::Recovery("promotion") => Ok(self.promotion.clone()),
            _ => Err(Unsupported("history")),
        }
    }

    fn create_workspace(&mut self, device: &str, repository: bool) -> Result<(), Unsupported> {
        let directory = Scratch::new()?;
        if repository {
            git(directory.path(), &["init", "-q"])?;
        }
        let workspace = Workspace {
            directory,
            repository,
            captures: 0,
        };
        self.workspaces.insert(device.to_owned(), workspace);
        Ok(())
    }

    fn checkpoint(&mut self, device: &str) -> Result<(), Unsupported> {
        let copy = if let Some(copy) = self.copy.take() {
            copy
        } else {
            let directory = Scratch::new()?;
            let store = Store::open(&directory.path().join("copy.redb")).map_err(|_| FAILED)?;
            Copy {
                store,
                _directory: directory,
            }
        };
        let copy = self.copy.insert(copy);
        let workspace = self
            .workspaces
            .get_mut(device)
            .ok_or(Unsupported("no workspace"))?;
        let evidence = TurnEvidence {
            attempt: AttemptId(ATTEMPT.to_owned()),
            objective: String::new(),
            acceptance: Vec::new(),
            completed: Vec::new(),
            tool_results: Vec::new(),
            provider_session: None,
            artifacts: Vec::new(),
        };
        let captured = capture(
            workspace.directory.path(),
            evidence,
            &mut copy.store,
            workspace.captures,
        )
        .map_err(|_| FAILED)?;
        let base = match (workspace.repository, workspace.captures) {
            (true, 0) => Some("git"),
            (false, 0) => Some("snapshot"),
            _ => None,
        };
        let changed = !captured.transferred.is_empty() && (workspace.repository || base.is_none());
        let delta = changed.then_some("delta");
        self.transfers
            .extend(base.into_iter().chain(delta).map(str::to_owned));
        workspace.captures += 1;
        Ok(())
    }

    fn restore(&mut self, device: &str) -> Result<(), Unsupported> {
        let store = &self.copy.as_ref().ok_or(Unsupported("no copy"))?.store;
        let checkpoint = Checkpoint::latest(store, &AttemptId(ATTEMPT.to_owned()))
            .map_err(|_| FAILED)?
            .ok_or(Unsupported("no checkpoint"))?;
        let directory = Scratch::new()?;
        restore(store, &checkpoint, directory.path()).map_err(|_| FAILED)?;
        self.restored.insert(device.to_owned(), directory);
        Ok(())
    }

    fn fence_off(&mut self, device: &str, prior: &str) -> Result<(), Unsupported> {
        self.fence = if self.down.contains(prior) {
            Some(Fence::VerifiedOff)
        } else if self.cuts.contains(&pair(device, prior)) {
            None
        } else {
            let generation = self.replica(device)?.lock().generation() + 1;
            let receipt = self
                .replica(prior)?
                .lock()
                .fence(generation)
                .map_err(|_| FAILED)?;
            Some(Fence::Receipt(receipt))
        };
        Ok(())
    }

    fn recover(&mut self, device: &str, confirmed: bool) -> Result<(), Unsupported> {
        let result = self
            .replica(device)?
            .lock()
            .take_over(Takeover::Manual { confirmed }, self.fence.as_ref());
        match result {
            Ok(_) | Err(ReplicaError::Unconfirmed) => {}
            Err(ReplicaError::Blocked(_)) => self.promotion = vec!["verify fence".to_owned()],
            Err(_) => return Err(FAILED),
        }
        self.count_writers();
        Ok(())
    }
}

fn git(directory: &Path, arguments: &[&str]) -> Result<String, Unsupported> {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=sim",
            "-c",
            "user.email=sim@example.invalid",
        ])
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()
        .map_err(|_| FAILED)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(FAILED)
    }
}
