use std::sync::{
    Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError,
    atomic::{AtomicBool, Ordering},
};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use orbist_domain::recovery::PromotionBlock;
use orbist_store::{Change, Record, Scope, Store, StoreError};

use crate::{
    Checkpoint,
    checkpoint::{checkout::Reservation, restore_reserved},
    consensus::{
        APPEND_BATCH, Ballot, Entry, Fence, FenceReceipt, Node, Payload, Rejection, State,
        Takeover, Topology,
    },
    durable::put,
    movement::shipment,
    wire::{Caller, Follower, Reply, Request},
};

const STATE_KEY: &str = "state";
const APPEND_ATTEMPTS: usize = 3;
const CONFIRMATION_LEASE: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum ReplicaError {
    #[error("Provide acceptance criteria or explicitly waive with No automated check")]
    MissingCriteria,
    #[error("this node does not hold authority")]
    NotLeader,
    #[error("this node already holds authority")]
    AlreadyLeading,
    #[error("the change has not reached the promised copies")]
    Unreplicated,
    #[error("authority is contested; irreversible actions are held")]
    Contested,
    #[error("{0}")]
    Blocked(PromotionBlock),
    #[error("takeover was not confirmed by an authorized operator")]
    Unconfirmed,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("damaged replicated record: {0}")]
    Damaged(#[from] serde_json::Error),
}

impl From<Rejection> for ReplicaError {
    fn from(rejection: Rejection) -> Self {
        match rejection {
            Rejection::NotLeader => Self::NotLeader,
            Rejection::AlreadyLeading => Self::AlreadyLeading,
            Rejection::Unreplicated => Self::Unreplicated,
            Rejection::Contested => Self::Contested,
            Rejection::Unconfirmed => Self::Unconfirmed,
            Rejection::Blocked(block) => Self::Blocked(block),
        }
    }
}

type MemberHandler = Box<dyn Fn(&Caller, &str) -> Option<String> + Send + Sync>;

type PhoneRoute = (String, Vec<std::net::SocketAddr>);

pub struct Replica {
    phone_route: Option<PhoneRoute>,
    phone_routes: std::collections::BTreeMap<String, PhoneRoute>,
    node: Node<Vec<Change>>,
    store: Store,
    persisted: Vec<u64>,
    confirmed_ms: u64,
    heard: u64,
    confirmed: Option<(u64, Instant)>,
    staging: Option<PathBuf>,
    election: Option<Election>,
    witness_reachable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Election {
    pub deposed: String,
    pub votes: Vec<String>,
    pub won: bool,
    pub stale: bool,
}

impl Replica {
    pub fn open(id: &str, store: Store, topology: Topology) -> Result<Self, ReplicaError> {
        orbist_trace::skip!("Reads replica state and the time of its last committed data");
        let mut confirmed_ms = 0;
        let log: Vec<Entry<Vec<Change>>> = store
            .records(Scope::Log)?
            .into_iter()
            .map(|record| serde_json::from_value(record.value))
            .collect::<Result<_, _>>()?;
        let node = match store.records(Scope::Consensus)?.pop() {
            Some(record) => {
                confirmed_ms = record.updated_at;
                let state: State = serde_json::from_value(record.value)?;
                Node::restore(id, state, log)
            }
            None => Node::new(id, topology),
        };
        let persisted = generations(&node);
        let mut replica = Self {
            node,
            store,
            persisted,
            confirmed_ms,
            heard: 0,
            confirmed: None,
            staging: None,
            election: None,
            witness_reachable: None,
            phone_route: None,
            phone_routes: std::collections::BTreeMap::new(),
        };
        replica.step(|_| ())?;
        Ok(replica)
    }

    #[must_use]
    pub fn authority(&self) -> Option<u64> {
        self.node.authority()
    }

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.node.generation()
    }

    #[must_use]
    pub fn id(&self) -> &str {
        self.node.id()
    }

    #[must_use]
    pub(crate) fn standby_fence(&self) -> Option<Request> {
        orbist_trace::skip!("Read-only standby eligibility and local log position");
        (self.authority().is_none()
            && self.leader() != self.id()
            && self.topology().witness.is_none()
            && self.topology().data_voters.len() == 2
            && self.topology().data_voters.iter().any(|n| n == self.id())
            && self.node.behind() == 0
            && self.confirmed_ms != 0
            && !self.contested())
        .then(|| Request::FenceStandby {
            generation: self.generation().saturating_add(1),
            successor: self.id().to_owned(),
            position: self.node.position(),
        })
    }

    #[must_use]
    pub fn holds(&self, peer: &str) -> bool {
        self.node.holds(peer)
    }

    #[must_use]
    pub fn leader(&self) -> &str {
        self.node.leader()
    }

    #[must_use]
    pub fn redirect(&self) -> &str {
        self.node.redirect()
    }

    #[must_use]
    pub fn contested(&self) -> bool {
        self.node.contested()
    }

    #[must_use]
    pub fn topology(&self) -> &Topology {
        self.node.topology()
    }

    #[must_use]
    pub fn confirms(&self, term: u64) -> bool {
        orbist_trace::skip!("Reads the authority confirmation kept by the replication heartbeat");
        self.authority() == Some(term)
            && !self.contested()
            && self.confirmed.is_some_and(|(confirmed, at)| {
                confirmed == term && at.elapsed() < CONFIRMATION_LEASE
            })
    }

    pub(crate) fn lookup(&self, scope: Scope, key: &str) -> Result<Option<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only store lookup");
        Ok(self.store.lookup(scope, key)?)
    }

    pub fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(self.store.records(scope)?)
    }

    pub(crate) fn records_with_prefix(
        &self,
        scope: Scope,
        prefix: &str,
    ) -> Result<Vec<Record>, ReplicaError> {
        orbist_trace::skip!("Read-only store prefix scan");
        Ok(self.store.records_with_prefix(scope, prefix)?)
    }

    pub fn submit(
        &mut self,
        changes: &[Change],
        peers: &mut [impl Follower],
    ) -> Result<(), ReplicaError> {
        let index = self.step(|node| node.propose(changes.to_vec()))??;
        self.replicate(peers)?;
        if self.node.commit() >= index {
            Ok(())
        } else {
            Err(ReplicaError::Unreplicated)
        }
    }

    pub fn replicate(&mut self, peers: &mut [impl Follower]) -> Result<(), ReplicaError> {
        if self.node.authority().is_none() {
            return Err(ReplicaError::NotLeader);
        }
        let committed = self.node.commit();
        self.send(peers)?;
        if self.node.commit() > committed {
            self.send(peers)?;
        }
        Ok(())
    }

    pub fn campaign(&mut self, peers: &mut [impl Follower]) -> Result<u64, ReplicaError> {
        let floor = peers
            .iter()
            .filter_map(|peer| match peer.call(Request::Status) {
                Some(Reply::Status { generation }) => Some(generation),
                _ => None,
            })
            .max()
            .unwrap_or_default();
        let deposed = self.node.leader().to_owned();
        let request = self.step(|node| node.campaign(floor))??;
        let mut votes = vec![request.candidate.clone()];
        let mut behind = false;
        if let Some(witness) = self.node.topology().witness.as_deref()
            && peers.iter().any(|peer| peer.id() == witness)
        {
            self.witness_reachable = Some(false);
        }
        for peer in peers.iter() {
            let Some(Reply::Vote(reply)) = peer.call(Request::Vote(request.clone())) else {
                continue;
            };
            if self.node.topology().witness.as_deref() == Some(peer.id()) {
                self.witness_reachable = Some(true);
            }
            if !self.node.verified_reply(peer.id(), &reply) {
                continue;
            }
            behind |= reply.ballot == Ballot::Behind;
            if reply.ballot == Ballot::Granted {
                votes.push(peer.id().to_owned());
            }
            if self.step(|node| node.on_vote_reply(&reply))?? {
                break;
            }
        }
        orbist_trace::event!("fleet.election", "generation": self.node.generation(), "votes": votes.len(), "won": self.node.authority().is_some(), "behind": behind);
        self.election = Some(Election {
            deposed,
            votes,
            won: self.node.authority().is_some(),
            stale: behind,
        });
        let Some(generation) = self.node.authority() else {
            return Err(ReplicaError::Blocked(if behind {
                PromotionBlock::StaleData
            } else {
                PromotionBlock::MajorityRequired
            }));
        };
        self.replicate(peers)?;
        Ok(generation)
    }

    pub fn fence(&mut self, generation: u64) -> Result<FenceReceipt, ReplicaError> {
        let result = self.step(|node| node.fence(generation))?;
        orbist_trace::event!("fleet.fence", "generation": generation, "success": result.is_ok());
        Ok(result?)
    }

    pub fn take_over(
        &mut self,
        takeover: Takeover,
        fence: Option<&Fence>,
    ) -> Result<u64, ReplicaError> {
        let result = self.step(|node| node.take_over(takeover, fence))?;
        orbist_trace::event!("fleet.takeover", "success": result.is_ok());
        Ok(result?)
    }

    pub fn hand_off(&mut self, target: &mut impl Follower) -> Result<(), ReplicaError> {
        self.replicate(std::slice::from_mut(target))?;
        if !matches!(target.call(Request::Status), Some(Reply::Status { .. })) {
            return Err(ReplicaError::Unreplicated);
        }
        let receipt = self.step(|node| node.release(target.id()))??;
        let answer = target.call(Request::AcceptHandoff(receipt));
        orbist_trace::event!("fleet.handoff", "success": matches!(answer, Some(Reply::Accepted(true))));
        match answer {
            Some(Reply::Accepted(true)) => Ok(()),
            _ => Err(ReplicaError::Unreplicated),
        }
    }

    pub fn readmit(&mut self, node: &str, peers: &mut [impl Follower]) -> Result<(), ReplicaError> {
        self.step(|leader| leader.readmit(node))??;
        self.replicate(peers)
    }

    pub fn appoint_witness(
        &mut self,
        node: &str,
        peers: &mut [impl Follower],
    ) -> Result<(), ReplicaError> {
        let index = self.step(|leader| leader.appoint_witness(node))??;
        self.replicate(peers)?;
        if self.node.commit() < index {
            return Err(ReplicaError::Unreplicated);
        }
        Ok(())
    }

    pub fn observe_claim(&mut self, generation: u64, claimant: &str) -> Result<(), ReplicaError> {
        self.step(|node| node.observe_claim(generation, claimant))
    }

    pub fn choose_self(&mut self, loser: &Fence) -> Result<u64, ReplicaError> {
        Ok(self.step(|node| node.choose_self(loser))??)
    }

    fn send(&mut self, peers: &mut [impl Follower]) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Frequent replication tick, campaign traces leadership transitions");
        for peer in peers {
            if let Some(mark) = self.node.watermark_for(peer.id()) {
                let replied = matches!(peer.call(Request::Watermark(mark)), Some(Reply::Witnessed));
                if self.node.topology().witness.as_deref() == Some(peer.id()) {
                    self.witness_reachable = Some(replied);
                }
                continue;
            }
            let mut mismatches = 0;
            while let Some(append) = self.node.append_for(peer.id()) {
                let carried = append.len();
                let Some(Reply::Append(reply)) = peer.call(Request::Append(append)) else {
                    break;
                };
                self.step(|node| node.on_append_reply(&reply))??;
                if let Some((pin, addresses)) = &reply.phone_route
                    && pin.len() == 43
                    && !addresses.is_empty()
                    && addresses.len() <= 9
                {
                    self.phone_routes
                        .insert(peer.id().to_owned(), (pin.clone(), addresses.clone()));
                }
                if reply.is_mismatch() {
                    mismatches += 1;
                    if mismatches >= APPEND_ATTEMPTS {
                        break;
                    }
                } else if carried < APPEND_BATCH {
                    break;
                }
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn election(&self) -> Option<&Election> {
        self.election.as_ref()
    }

    pub fn accept_moves_into(&mut self, directory: PathBuf) {
        self.staging = Some(directory);
    }

    fn stage(&self, moving: &str, projects: &[String]) -> Result<(), String> {
        orbist_trace::event!("replica.stage", "projects": projects.len());
        let staging = self
            .staging
            .as_ref()
            .ok_or("this computer does not accept home moves")?;
        let staged = staging.join(moving);
        let _reservation = Reservation::tree(&staged, None).map_err(|error| error.to_string())?;
        if staged.exists() {
            fs::remove_dir_all(&staged).map_err(|error| error.to_string())?;
        }
        fs::create_dir_all(&staged).map_err(|error| error.to_string())?;
        for project in projects {
            let attempt = shipment(moving, project);
            let checkpoint = Checkpoint::latest(&self.store, &attempt)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| format!("project {project} has not arrived"))?;
            restore_reserved(&self.store, &checkpoint, &staged.join(project))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub fn phone_endpoint(&mut self, pin: String, addresses: Vec<std::net::SocketAddr>) {
        orbist_trace::skip!(
            "Publish the standby TLS pin to the home on authenticated replication only"
        );
        self.phone_route = Some((pin, addresses));
    }

    pub fn answer(&mut self, request: Request) -> Result<Reply, ReplicaError> {
        orbist_trace::skip!("Replication request dispatch, step traces changes of authority");
        Ok(match request {
            Request::Status => Reply::Status {
                generation: self.generation(),
            },
            Request::Append(append) => {
                self.heard += 1;
                let mut reply = self.step(|node| node.on_append(append))?;
                reply.phone_route.clone_from(&self.phone_route);
                Reply::Append(reply)
            }
            Request::Watermark(mark) => {
                if !self.step(|node| node.observe_watermark(&mark))? {
                    return Err(ReplicaError::Unconfirmed);
                }
                Reply::Witnessed
            }
            Request::Vote(vote) => {
                let reply = self.step(|node| node.on_vote(&vote))?;
                self.heard += u64::from(reply.ballot == Ballot::Granted);
                Reply::Vote(reply)
            }
            Request::Fence { generation } => {
                Reply::Fenced(self.step(|node| node.fence(generation))?.ok())
            }
            Request::FenceStandby {
                generation,
                successor,
                position,
            } => Reply::Fenced(
                self.step(|node| node.fence_standby(generation, successor, position))?,
            ),
            Request::AcceptHandoff(receipt) => {
                Reply::Accepted(self.step(|node| node.accept_handoff(&receipt))?.is_ok())
            }
            Request::Member(_) => Reply::Member(None),
            Request::Stage { moving, projects } => {
                Reply::Staged(self.stage(&moving, &projects).err())
            }
        })
    }

    #[must_use]
    pub fn heard(&self) -> u64 {
        self.heard
    }

    fn step<R>(
        &mut self,
        transition: impl FnOnce(&mut Node<Vec<Change>>) -> R,
    ) -> Result<R, ReplicaError> {
        let before = self.node.clone();
        let result = transition(&mut self.node);
        if let Err(error) = self.persist(before.commit()) {
            self.node = before;
            return Err(error);
        }
        if before.authority() != self.node.authority() {
            self.confirmed = self.node.authority().map(|term| (term, Instant::now()));
        }
        if before.authority() != self.node.authority() || before.leader() != self.node.leader() {
            orbist_trace::event!("fleet.authority", "generation": self.node.generation(), "leading": self.node.authority().is_some());
        }
        Ok(result)
    }

    #[must_use]
    pub fn copy_status(&self) -> (Option<u64>, bool) {
        orbist_trace::skip!("Read-only committed copy time and pending log tail");
        let waiting = self.authority().is_some()
            && self
                .node
                .log()
                .last()
                .is_some_and(|entry| entry.index > self.node.commit());
        (
            (self.confirmed_ms != 0).then_some(self.confirmed_ms),
            waiting,
        )
    }

    #[must_use]
    pub fn standby_status(&self) -> orbist_protocol::fleet::StandbyView {
        orbist_trace::skip!("Read-only standby readiness projection for the Devices board");
        let topology = self.node.topology();
        let active = if self.node.authority().is_some() {
            self.node.id().to_owned()
        } else if !self.node.redirect().is_empty() {
            self.node.redirect().to_owned()
        } else {
            self.node.leader().to_owned()
        };
        let tip = self.node.position().1;
        let other = topology
            .data_voters
            .iter()
            .find(|voter| voter.as_str() != self.node.id());
        let (standby, standby_behind, tip) = if self.node.authority().is_some() {
            let mut lagging: Option<(String, u64)> = None;
            for voter in &topology.data_voters {
                if voter == self.node.id() {
                    continue;
                }
                let behind = tip.saturating_sub(self.node.matched(voter));
                if lagging.as_ref().is_none_or(|(_, best)| behind > *best) {
                    lagging = Some((voter.clone(), behind));
                }
            }
            match lagging {
                Some((name, behind)) => (Some(name), behind, tip),
                None => (None, 0, tip),
            }
        } else {
            let behind = self.node.behind();
            let name = if behind > 0 {
                Some(self.node.id().to_owned())
            } else {
                other.cloned()
            };
            (name, behind, tip.saturating_add(behind))
        };
        let voters = topology.data_voters.len() + usize::from(topology.witness.is_some());
        let required = voters / 2 + 1;
        let election = self
            .election
            .as_ref()
            .map(|e| orbist_protocol::fleet::ElectionView {
                deposed: e.deposed.clone(),
                votes: e.votes.clone(),
                won: e.won,
                required,
                stale: e.stale,
            });
        orbist_protocol::fleet::StandbyView {
            phone_routes: self
                .phone_routes
                .iter()
                .filter(|(name, _)| topology.data_voters.contains(name))
                .map(|(name, route)| (name.clone(), route.clone()))
                .collect(),
            active,
            commit_index: self.node.commit(),
            tip,
            last_confirmed_ms: (self.confirmed_ms != 0).then_some(self.confirmed_ms),
            standby,
            standby_behind,
            witness: topology.witness.clone(),
            witness_reachable: topology.witness.as_ref().and(self.witness_reachable),
            election,
            contested: self.node.contested(),
        }
    }

    fn persist(&mut self, applied: u64) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Replica step records authority changes after atomic persistence");
        let mut confirmed_ms = self.confirmed_ms;
        let log = self.node.log();
        let kept = log
            .iter()
            .zip(&self.persisted)
            .take_while(|(entry, generation)| entry.generation == **generation)
            .count();
        let mut changes: Vec<Change> = (kept..self.persisted.len())
            .map(|index| Change::Delete {
                scope: Scope::Log,
                key: log_key(index as u64 + 1),
            })
            .collect();
        for entry in &log[kept..] {
            changes.push(put(Scope::Log, &log_key(entry.index), entry, entry.index)?);
        }
        for entry in log {
            if let Payload::Data(data) = &entry.payload
                && entry.index > applied
                && entry.index <= self.node.commit()
            {
                changes.extend(data.iter().cloned());
                confirmed_ms = crate::device::wall_ms().unwrap_or(confirmed_ms);
            }
        }
        changes.push(put(
            Scope::Consensus,
            STATE_KEY,
            self.node.state(),
            confirmed_ms,
        )?);
        self.store.apply(&changes)?;
        self.confirmed_ms = confirmed_ms;
        self.persisted = generations(&self.node);
        Ok(())
    }
}

fn generations(node: &Node<Vec<Change>>) -> Vec<u64> {
    node.log().iter().map(|entry| entry.generation).collect()
}

fn log_key(index: u64) -> String {
    format!("{index:020}")
}

#[derive(Clone)]
pub struct Link {
    id: String,
    replica: Arc<Mutex<Replica>>,
    severed: Arc<AtomicBool>,
    members: Arc<OnceLock<MemberHandler>>,
}

impl Link {
    #[must_use]
    pub fn new(replica: Replica) -> Self {
        Self {
            id: replica.node.id().to_owned(),
            replica: Arc::new(Mutex::new(replica)),
            severed: Arc::new(AtomicBool::new(false)),
            members: Arc::new(OnceLock::new()),
        }
    }

    pub fn answer_members(
        &self,
        handler: impl Fn(&Caller, &str) -> Option<String> + Send + Sync + 'static,
    ) {
        let _already = self.members.set(Box::new(handler)).is_err();
    }

    pub(crate) fn member(&self, from: String, body: &str) -> Option<String> {
        let handler = self.members.get()?;
        let caller = {
            let replica = self.lock();
            Caller {
                from,
                leader: replica.leader().to_owned(),
                generation: replica.generation(),
            }
        };
        handler(&caller, body)
    }

    pub fn lock(&self) -> MutexGuard<'_, Replica> {
        self.replica.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn confirm(&self, peers: &[impl Follower]) -> bool {
        let started = Instant::now();
        let (term, topology, local) = {
            let home = self.lock();
            let Some(term) = home.authority() else {
                return false;
            };
            (term, home.topology().clone(), home.id().to_owned())
        };
        let voters = topology.witness.iter().chain(&topology.data_voters);
        let majority = voters.clone().count() / 2 + 1;
        let mut confirmed = 1;
        let mut superseded = false;
        for voter in voters.filter(|voter| *voter != &local) {
            if confirmed >= majority {
                break;
            }
            if let Some(peer) = peers.iter().find(|peer| peer.id() == voter)
                && let Some(Reply::Status { generation }) = peer.call(Request::Status)
            {
                if generation > term {
                    superseded = true;
                    break;
                }
                confirmed += usize::from(generation == term);
            }
        }
        let held = !superseded && confirmed >= majority;
        let mut home = self.lock();
        if home.authority() == Some(term) {
            home.confirmed = held.then_some((term, started));
        }
        if !held {
            orbist_trace::event!("fleet.authority_unconfirmed", "generation": term, "confirmed": confirmed, "superseded": superseded);
        }
        held
    }

    pub fn sever(&self) {
        self.severed.store(true, Ordering::SeqCst);
    }

    pub fn restore(&self) {
        self.severed.store(false, Ordering::SeqCst);
    }

    fn reach(&self) -> Option<MutexGuard<'_, Replica>> {
        if self.severed.load(Ordering::SeqCst) {
            return None;
        }
        match self.replica.try_lock() {
            Ok(replica) => Some(replica),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }
}

impl Follower for Link {
    fn id(&self) -> &str {
        &self.id
    }

    fn call(&self, request: Request) -> Option<Reply> {
        self.reach()?.answer(request).ok()
    }
}
