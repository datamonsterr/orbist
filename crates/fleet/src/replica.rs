use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError, TryLockError,
    atomic::{AtomicBool, Ordering},
};

use orbist_domain::recovery::PromotionBlock;
use orbist_store::{Change, Record, Scope, Store, StoreError};

use crate::{
    consensus::{
        Ballot, Entry, Fence, FenceReceipt, Node, Payload, Rejection, State, Takeover, Topology,
    },
    durable::put,
};

const STATE_KEY: &str = "state";
const APPEND_ATTEMPTS: usize = 2;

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

pub struct Replica {
    node: Node<Vec<Change>>,
    store: Store,
    persisted: Vec<u64>,
}

impl Replica {
    pub fn open(id: &str, store: Store, topology: Topology) -> Result<Self, ReplicaError> {
        let log: Vec<Entry<Vec<Change>>> = store
            .records(Scope::Log)?
            .into_iter()
            .map(|record| serde_json::from_value(record.value))
            .collect::<Result<_, _>>()?;
        let node = match store.records(Scope::Consensus)?.pop() {
            Some(record) => {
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
    pub fn topology(&self) -> &Topology {
        self.node.topology()
    }

    pub fn records(&self, scope: Scope) -> Result<Vec<Record>, ReplicaError> {
        Ok(self.store.records(scope)?)
    }

    pub fn submit(&mut self, changes: &[Change], peers: &mut [Link]) -> Result<(), ReplicaError> {
        let index = self.step(|node| node.propose(changes.to_vec()))??;
        self.replicate(peers)?;
        if self.node.commit() >= index {
            Ok(())
        } else {
            Err(ReplicaError::Unreplicated)
        }
    }

    pub fn replicate(&mut self, peers: &mut [Link]) -> Result<(), ReplicaError> {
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

    pub fn campaign(&mut self, peers: &mut [Link]) -> Result<u64, ReplicaError> {
        let floor = peers
            .iter()
            .filter_map(Link::promised)
            .max()
            .unwrap_or_default();
        let request = self.step(|node| node.campaign(floor))??;
        let mut behind = false;
        for peer in peers.iter() {
            let Some(mut voter) = peer.reach() else {
                continue;
            };
            let reply = voter.step(|node| node.on_vote(&request))?;
            behind |= reply.ballot == Ballot::Behind;
            if self.step(|node| node.on_vote_reply(&reply))?? {
                break;
            }
        }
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
        Ok(self.step(|node| node.fence(generation))??)
    }

    pub fn take_over(
        &mut self,
        takeover: Takeover,
        fence: Option<&Fence>,
    ) -> Result<u64, ReplicaError> {
        Ok(self.step(|node| node.take_over(takeover, fence))??)
    }

    pub fn hand_off(&mut self, target: &mut Link) -> Result<(), ReplicaError> {
        self.replicate(std::slice::from_mut(target))?;
        let mut successor = target.reach().ok_or(ReplicaError::Unreplicated)?;
        let receipt = self.step(|node| node.release(successor.node.id()))??;
        successor.step(|node| node.accept_handoff(&receipt))??;
        Ok(())
    }

    pub fn readmit(&mut self, node: &str, peers: &mut [Link]) -> Result<(), ReplicaError> {
        self.step(|leader| leader.readmit(node))??;
        self.replicate(peers)
    }

    pub fn appoint_witness(&mut self, node: &str, peers: &mut [Link]) -> Result<(), ReplicaError> {
        self.step(|leader| leader.appoint_witness(node))??;
        self.replicate(peers)
    }

    pub fn observe_claim(&mut self, generation: u64, claimant: &str) -> Result<(), ReplicaError> {
        self.step(|node| node.observe_claim(generation, claimant))
    }

    pub fn choose_self(&mut self, loser: &Fence) -> Result<u64, ReplicaError> {
        Ok(self.step(|node| node.choose_self(loser))??)
    }

    fn send(&mut self, peers: &mut [Link]) -> Result<(), ReplicaError> {
        for peer in peers {
            let Some(mut follower) = peer.reach() else {
                continue;
            };
            for _ in 0..APPEND_ATTEMPTS {
                let Some(append) = self.node.append_for(follower.node.id()) else {
                    break;
                };
                let reply = follower.step(|node| node.on_append(append))?;
                self.step(|node| node.on_append_reply(&reply))??;
            }
        }
        Ok(())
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
        Ok(result)
    }

    fn persist(&mut self, applied: u64) -> Result<(), ReplicaError> {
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
            }
        }
        changes.push(put(Scope::Consensus, STATE_KEY, self.node.state(), 0)?);
        self.store.apply(&changes)?;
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
        self.reach().map(|replica| replica.generation())
    }
}
