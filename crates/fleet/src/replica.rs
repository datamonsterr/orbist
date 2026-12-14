use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError, TryLockError,
    atomic::{AtomicBool, Ordering},
};

use orbist_domain::recovery::{
    CommittedTopology, PromotionAuthorization, PromotionBlock, PromotionEvidence, admit_promotion,
};
use orbist_store::{Change, Record, Scope, Store, StoreError};
use serde::{Deserialize, Serialize};

use crate::durable::put;

const STATE_KEY: &str = "state";
const COPIES_WITH_STANDBY: usize = 2;

#[derive(Debug, thiserror::Error)]
pub enum ReplicaError {
    #[error("this node does not hold authority")]
    NotLeader,
    #[error("this node already holds authority")]
    AlreadyLeading,
    #[error("the change has not reached the promised copies")]
    Unreplicated,
    #[error("authority is contested; irreversible actions are held")]
    Contested,
    #[error("promotion blocked: {0:?}")]
    Blocked(PromotionBlock),
    #[error("takeover was not confirmed by an authorized operator")]
    Unconfirmed,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("damaged replicated record: {0}")]
    Damaged(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topology {
    pub data_voters: Vec<String>,
    pub witness: Option<String>,
}

impl Topology {
    fn voters(&self) -> usize {
        self.data_voters.len() + usize::from(self.witness.is_some())
    }

    fn holds_data(&self, node: &str) -> bool {
        self.data_voters.iter().any(|voter| voter == node)
    }

    fn votes(&self, node: &str) -> bool {
        self.holds_data(node) || self.witness.as_deref() == Some(node)
    }

    fn copies_needed(&self) -> usize {
        self.data_voters.len().min(COPIES_WITH_STANDBY)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct State {
    promised: u64,
    leader: String,
    leading: bool,
    commit: u64,
    contested: bool,
    current: bool,
    watermark: (u64, u64),
    topology: Topology,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum Payload {
    Barrier,
    Changes(Vec<Change>),
    Topology(Topology),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    generation: u64,
    index: u64,
    payload: Payload,
}

struct Append {
    generation: u64,
    leader: String,
    after: u64,
    entries: Vec<Entry>,
    commit: u64,
}

enum AppendReply {
    Stale { promised: u64 },
    Rival,
    Copied { node: String, last: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VoteReply {
    Granted,
    Behind,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenceReceipt {
    node: String,
    generation: u64,
    position: (u64, u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fence {
    Receipt(FenceReceipt),
    VerifiedOff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takeover {
    Planned,
    Manual { confirmed: bool },
}

pub struct Replica {
    id: String,
    store: Store,
    state: State,
    log: Vec<Entry>,
}

impl Replica {
    pub fn open(id: &str, store: Store, topology: Topology) -> Result<Self, ReplicaError> {
        let stored = store.records(Scope::Consensus)?.pop();
        let state = if let Some(record) = stored {
            serde_json::from_value(record.value)?
        } else {
            let leader = topology.data_voters.first().cloned().unwrap_or_default();
            State {
                promised: 1,
                leading: leader == id,
                leader,
                commit: 0,
                contested: false,
                current: true,
                watermark: (0, 0),
                topology,
            }
        };
        let log = store
            .records(Scope::Log)?
            .into_iter()
            .map(|record| serde_json::from_value(record.value))
            .collect::<Result<_, _>>()?;
        let mut replica = Self {
            id: id.to_owned(),
            store,
            state,
            log,
        };
        replica.save(&[])?;
        Ok(replica)
    }

    #[must_use]
    pub fn authority(&self) -> Option<u64> {
        self.state.leading.then_some(self.state.promised)
    }

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.state.promised
    }

    #[must_use]
    pub fn topology(&self) -> &Topology {
        &self.state.topology
    }

    pub fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(self.store.records(scope)?)
    }

    pub fn submit(&mut self, changes: &[Change], peers: &mut [Link]) -> Result<(), ReplicaError> {
        self.check_writable()?;
        let index = self.push(Payload::Changes(changes.to_vec()))?;
        self.replicate(peers)?;
        if self.state.commit >= index {
            Ok(())
        } else {
            Err(ReplicaError::Unreplicated)
        }
    }

    pub fn replicate(&mut self, peers: &mut [Link]) -> Result<(), ReplicaError> {
        if !self.state.leading {
            return Err(ReplicaError::NotLeader);
        }
        let copied = self.send(peers)?;
        let index = self
            .log
            .iter()
            .rev()
            .take_while(|entry| entry.index > self.state.commit)
            .filter(|entry| entry.generation == self.state.promised)
            .find(|entry| {
                let others = copied.iter().filter(|last| **last >= entry.index).count();
                let own = usize::from(self.state.topology.holds_data(&self.id));
                others + own >= self.state.topology.copies_needed()
            })
            .map(|entry| entry.index);
        if let Some(index) = index {
            self.commit_through(index)?;
            self.send(peers)?;
        }
        Ok(())
    }

    pub fn campaign(&mut self, peers: &mut [Link]) -> Result<u64, ReplicaError> {
        if self.state.leading {
            return Err(ReplicaError::AlreadyLeading);
        }
        let topology = self.state.topology.clone();
        let blocked = |block| Err(ReplicaError::Blocked(block));
        if !topology.holds_data(&self.id) {
            return blocked(PromotionBlock::IneligibleCandidate);
        }
        match topology.voters() {
            0 | 1 => return blocked(PromotionBlock::MajorityRequired),
            2 => return blocked(PromotionBlock::HandoffOrManualRecoveryRequired),
            _ => {}
        }
        let previous = self.state.promised;
        let generation = peers
            .iter()
            .filter_map(Link::promised)
            .fold(previous, u64::max)
            + 1;
        self.state.promised = generation;
        self.state.contested = false;
        self.save(&[])?;
        let position = self.position();
        let mut voters = vec![self.id.clone()];
        let mut behind = false;
        for peer in peers.iter() {
            let Some(mut replica) = peer.reach() else {
                continue;
            };
            if !topology.votes(&replica.id) {
                continue;
            }
            match replica.vote(generation, position)? {
                VoteReply::Granted => voters.push(replica.id.clone()),
                VoteReply::Behind => behind = true,
                VoteReply::Refused => {}
            }
        }
        if voters.len() * 2 <= topology.voters() {
            return blocked(if behind {
                PromotionBlock::StaleData
            } else {
                PromotionBlock::MajorityRequired
            });
        }
        let ballot: Vec<&str> = voters.iter().map(String::as_str).collect();
        self.admit(
            previous,
            generation,
            true,
            self.state.current,
            PromotionAuthorization::VerifiedVotes(&ballot),
        )?;
        self.lead(generation, peers)?;
        Ok(generation)
    }

    pub fn fence(&mut self, generation: u64) -> Result<FenceReceipt, ReplicaError> {
        if generation <= self.state.promised {
            return Err(ReplicaError::Blocked(PromotionBlock::StaleEpoch));
        }
        self.state.promised = generation;
        self.state.leading = false;
        self.save(&[])?;
        Ok(FenceReceipt {
            node: self.id.clone(),
            generation,
            position: self.position(),
        })
    }

    pub fn take_over(
        &mut self,
        takeover: Takeover,
        fence: Option<&Fence>,
    ) -> Result<u64, ReplicaError> {
        match (takeover, fence) {
            (Takeover::Manual { confirmed: false }, _) => return Err(ReplicaError::Unconfirmed),
            (Takeover::Planned, Some(Fence::VerifiedOff) | None) => {
                return Err(ReplicaError::Blocked(PromotionBlock::PriorLeaderUnfenced));
            }
            _ => {}
        }
        let previous = self.state.promised;
        let prior = self.state.leader.clone();
        let (generation, fenced, current) = match fence {
            Some(Fence::Receipt(receipt)) => (
                receipt.generation,
                receipt.node == prior && receipt.generation > previous,
                self.state.current && self.position() >= receipt.position,
            ),
            Some(Fence::VerifiedOff) => (previous + 1, true, self.state.current),
            None => (previous + 1, false, self.state.current),
        };
        let authorization = match takeover {
            Takeover::Planned => PromotionAuthorization::PlannedHandoff,
            Takeover::Manual { .. } => PromotionAuthorization::AuthorizedManualRecovery,
        };
        self.admit(previous, generation, fenced, current, authorization)?;
        self.state.promised = generation;
        self.state.leading = true;
        self.state.leader.clone_from(&self.id);
        if takeover != Takeover::Planned {
            let mut topology = self.state.topology.clone();
            topology.data_voters.retain(|voter| *voter != prior);
            topology.witness = None;
            self.state.topology = topology.clone();
            self.push(Payload::Topology(topology))?;
        }
        self.lead(generation, &mut [])?;
        Ok(generation)
    }

    pub fn hand_off(&mut self, target: &mut Link) -> Result<(), ReplicaError> {
        self.check_writable()?;
        self.replicate(std::slice::from_mut(target))?;
        let mut successor = target.reach().ok_or(ReplicaError::Unreplicated)?;
        if successor.position() != self.position() {
            return Err(ReplicaError::Unreplicated);
        }
        let topology = &self.state.topology;
        if !topology.holds_data(&successor.id) {
            return Err(ReplicaError::Blocked(PromotionBlock::IneligibleCandidate));
        }
        let majority_needed = topology.voters() > COPIES_WITH_STANDBY;
        let receipt = self.fence(self.state.promised + 1)?;
        if majority_needed {
            successor.accept_handoff(&self.id, receipt.generation)?;
        } else {
            successor.take_over(Takeover::Planned, Some(&Fence::Receipt(receipt)))?;
        }
        self.state.leader.clone_from(&successor.id);
        self.save(&[])
    }

    fn accept_handoff(&mut self, prior: &str, generation: u64) -> Result<(), ReplicaError> {
        let votes = [prior, self.id.as_str()];
        self.admit(
            self.state.promised,
            generation,
            true,
            self.state.current,
            PromotionAuthorization::VerifiedVotes(&votes),
        )?;
        self.lead(generation, &mut [])
    }

    pub fn readmit(&mut self, node: &str, peers: &mut [Link]) -> Result<(), ReplicaError> {
        self.check_writable()?;
        let mut topology = self.state.topology.clone();
        if !topology.holds_data(node) {
            topology.data_voters.push(node.to_owned());
        }
        self.state.topology = topology.clone();
        self.push(Payload::Topology(topology))?;
        self.replicate(peers)
    }

    pub fn observe_claim(&mut self, generation: u64, claimant: &str) -> Result<(), ReplicaError> {
        if claimant == self.id {
            return Ok(());
        }
        if generation > self.state.promised {
            self.state.promised = generation;
            self.state.leading = false;
        } else if generation == self.state.promised && self.state.leading {
            self.state.contested = true;
        }
        self.save(&[])
    }

    pub fn choose_self(&mut self, loser: &Fence) -> Result<u64, ReplicaError> {
        if !self.state.contested {
            return Err(ReplicaError::Blocked(
                PromotionBlock::HandoffOrManualRecoveryRequired,
            ));
        }
        let generation = match loser {
            Fence::Receipt(receipt) if receipt.generation > self.state.promised => {
                receipt.generation
            }
            Fence::Receipt(_) => {
                return Err(ReplicaError::Blocked(PromotionBlock::PriorLeaderUnfenced));
            }
            Fence::VerifiedOff => self.state.promised + 1,
        };
        self.state.promised = generation;
        self.state.leading = true;
        self.state.contested = false;
        self.lead(generation, &mut [])?;
        Ok(generation)
    }

    fn check_writable(&self) -> Result<(), ReplicaError> {
        if !self.state.leading {
            Err(ReplicaError::NotLeader)
        } else if self.state.contested {
            Err(ReplicaError::Contested)
        } else {
            Ok(())
        }
    }

    fn admit(
        &self,
        previous: u64,
        generation: u64,
        fenced: bool,
        current: bool,
        authorization: PromotionAuthorization<'_>,
    ) -> Result<(), ReplicaError> {
        let data: Vec<&str> = self
            .state
            .topology
            .data_voters
            .iter()
            .map(String::as_str)
            .collect();
        let topology = CommittedTopology {
            data_voters: &data,
            witness: self.state.topology.witness.as_deref(),
            leader: &self.state.leader,
            epoch: previous,
        };
        let evidence = PromotionEvidence {
            candidate: &self.id,
            epoch: generation,
            eligible: true,
            data_current: current,
            prior_leader_fenced: fenced,
            authorization,
        };
        admit_promotion(&topology, &evidence).map_err(ReplicaError::Blocked)
    }

    fn lead(&mut self, generation: u64, peers: &mut [Link]) -> Result<(), ReplicaError> {
        self.state.promised = generation;
        self.state.leading = true;
        self.state.leader.clone_from(&self.id);
        self.push(Payload::Barrier)?;
        self.replicate(peers)
    }

    fn position(&self) -> (u64, u64) {
        self.log
            .last()
            .map_or((0, 0), |entry| (entry.generation, entry.index))
    }

    fn push(&mut self, payload: Payload) -> Result<u64, ReplicaError> {
        let index = self.position().1 + 1;
        let entry = Entry {
            generation: self.state.promised,
            index,
            payload,
        };
        let change = log_change(&entry)?;
        self.log.push(entry);
        self.save(&[change])?;
        Ok(index)
    }

    fn save(&mut self, changes: &[Change]) -> Result<(), ReplicaError> {
        let mut changes = changes.to_vec();
        changes.push(put(Scope::Consensus, STATE_KEY, &self.state, 0)?);
        Ok(self.store.apply(&changes)?)
    }

    fn commit_through(&mut self, index: u64) -> Result<(), ReplicaError> {
        let applied: Vec<Change> = self
            .log
            .iter()
            .filter(|entry| entry.index > self.state.commit && entry.index <= index)
            .filter_map(|entry| match &entry.payload {
                Payload::Changes(changes) => Some(changes.clone()),
                Payload::Barrier | Payload::Topology(_) => None,
            })
            .flatten()
            .collect();
        self.state.commit = self.state.commit.max(index);
        self.save(&applied)
    }

    fn send(&mut self, peers: &mut [Link]) -> Result<Vec<u64>, ReplicaError> {
        let mut copied = Vec::new();
        for peer in peers {
            let Some(mut replica) = peer.reach() else {
                continue;
            };
            let after = replica.state.commit;
            let append = Append {
                generation: self.state.promised,
                leader: self.id.clone(),
                after,
                entries: self
                    .log
                    .iter()
                    .filter(|entry| entry.index > after)
                    .cloned()
                    .collect(),
                commit: self.state.commit,
            };
            match replica.append(append)? {
                AppendReply::Rival => {
                    self.state.contested = true;
                    self.save(&[])?;
                    return Err(ReplicaError::Contested);
                }
                AppendReply::Stale { promised } => {
                    self.state.promised = promised.max(self.state.promised);
                    self.state.leading = false;
                    self.save(&[])?;
                    return Err(ReplicaError::NotLeader);
                }
                AppendReply::Copied { node, last } => {
                    if self.state.topology.holds_data(&node) {
                        copied.push(last);
                    }
                }
            }
        }
        Ok(copied)
    }

    fn append(&mut self, append: Append) -> Result<AppendReply, ReplicaError> {
        let rival = append.generation == self.state.promised
            && self.state.leading
            && append.leader != self.id;
        if rival {
            self.state.contested = true;
            self.save(&[])?;
            return Ok(AppendReply::Rival);
        }
        if append.generation < self.state.promised {
            return Ok(AppendReply::Stale {
                promised: self.state.promised,
            });
        }
        self.state.promised = append.generation;
        self.state.leader = append.leader;
        self.state.leading = false;
        self.state.contested = false;
        if self.state.topology.witness.as_deref() == Some(self.id.as_str()) {
            if let Some(entry) = append
                .entries
                .iter()
                .rev()
                .find(|entry| entry.index <= append.commit)
            {
                self.state.watermark = (entry.generation, entry.index);
            }
            self.state.commit = append.commit;
            self.save(&[])?;
            return Ok(AppendReply::Copied {
                node: self.id.clone(),
                last: 0,
            });
        }
        let mut changes: Vec<Change> = self
            .log
            .iter()
            .filter(|entry| entry.index > append.after)
            .map(|entry| Change::Delete {
                scope: Scope::Log,
                key: log_key(entry.index),
            })
            .collect();
        self.log.retain(|entry| entry.index <= append.after);
        for entry in append.entries {
            if let Payload::Topology(topology) = &entry.payload {
                self.state.topology = topology.clone();
            }
            changes.push(log_change(&entry)?);
            self.log.push(entry);
        }
        self.save(&changes)?;
        let last = self.position().1;
        self.state.current = last >= append.commit;
        self.commit_through(append.commit.min(last))?;
        Ok(AppendReply::Copied {
            node: self.id.clone(),
            last,
        })
    }

    fn vote(&mut self, generation: u64, position: (u64, u64)) -> Result<VoteReply, ReplicaError> {
        if generation <= self.state.promised {
            return Ok(VoteReply::Refused);
        }
        let newest = self.position().max(self.state.watermark);
        if position < newest {
            return Ok(VoteReply::Behind);
        }
        self.state.promised = generation;
        self.state.leading = false;
        self.state.contested = false;
        self.save(&[])?;
        Ok(VoteReply::Granted)
    }
}

fn log_key(index: u64) -> String {
    format!("{index:020}")
}

fn log_change(entry: &Entry) -> Result<Change, ReplicaError> {
    put(Scope::Log, &log_key(entry.index), entry, entry.index)
}

#[derive(Clone)]
pub struct Link {
    replica: Arc<Mutex<Replica>>,
    severed: Arc<AtomicBool>,
}

impl Link {
    #[must_use]
    pub fn new(replica: Replica) -> Self {
        Self {
            replica: Arc::new(Mutex::new(replica)),
            severed: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Replica> {
        self.replica.lock().unwrap_or_else(PoisonError::into_inner)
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

    fn promised(&self) -> Option<u64> {
        self.reach().map(|replica| replica.state.promised)
    }
}
