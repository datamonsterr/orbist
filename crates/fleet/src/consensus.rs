pub mod witness;
use std::collections::{BTreeMap, BTreeSet};

use orbist_domain::recovery::{
    CommittedTopology, PromotionAuthorization, PromotionBlock, PromotionEvidence, admit_promotion,
};
use serde::{Deserialize, Serialize};

const COPIES_WITH_STANDBY: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    NotLeader,
    AlreadyLeading,
    Unreplicated,
    Contested,
    Unconfirmed,
    Blocked(PromotionBlock),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct State {
    promised: u64,
    leader: String,
    leading: bool,
    commit: u64,
    contested: bool,
    current: bool,
    #[serde(default)]
    voted_for: Option<String>,
    watermark: (u64, u64),
    topology: Topology,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Payload<T> {
    Barrier,
    Data(T),
    Topology(Topology),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Entry<T> {
    pub generation: u64,
    pub index: u64,
    #[serde(default)]
    pub writer: String,
    pub payload: Payload<T>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Append<T> {
    pub generation: u64,
    pub leader: String,
    after: u64,
    after_generation: u64,
    #[serde(default)]
    after_writer: String,
    entries: Vec<Entry<T>>,
    commit: u64,
    committed: (u64, u64),
    witness: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Copied {
    Stale {
        promised: u64,
        #[serde(default)]
        leader: String,
    },
    Rival,
    Witnessed,
    Mismatch {
        commit: u64,
    },
    Through(u64),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AppendReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) phone_route: Option<(String, Vec<std::net::SocketAddr>)>,
    node: String,
    generation: u64,
    outcome: Copied,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Watermark {
    pub leader: String,
    topology: Topology,
    generation: u64,
    committed: (u64, u64),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct VoteRequest {
    #[serde(default)]
    topology: Option<Topology>,
    pub candidate: String,
    generation: u64,
    position: (u64, u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Ballot {
    Granted,
    Behind,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct VoteReply {
    node: String,
    generation: u64,
    pub ballot: Ballot,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FenceReceipt {
    node: String,
    generation: u64,
    position: (u64, u64),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Fence {
    Receipt(FenceReceipt),
    VerifiedOff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takeover {
    Planned,
    Manual { confirmed: bool },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct Volatile {
    redirect: Option<String>,
    campaign: Option<u64>,
    votes: BTreeSet<String>,
    matched: BTreeMap<String, u64>,
    next: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Node<T> {
    id: String,
    state: State,
    log: Vec<Entry<T>>,
    volatile: Volatile,
}

pub(crate) const APPEND_BATCH: usize = 64;

#[must_use]
pub fn admits_generation(seen: u64, offered: u64) -> bool {
    offered >= seen
}

fn length(index: u64) -> usize {
    usize::try_from(index).unwrap_or(usize::MAX)
}

impl<T> Append<T> {
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl AppendReply {
    #[must_use]
    pub fn is_mismatch(&self) -> bool {
        matches!(self.outcome, Copied::Mismatch { .. })
    }
}

impl<T: Clone> Node<T> {
    #[must_use]
    pub fn new(id: &str, topology: Topology) -> Self {
        let leader = topology.data_voters.first().cloned().unwrap_or_default();
        let state = State {
            promised: 1,
            leading: leader == id,
            leader,
            commit: 0,
            contested: false,
            current: true,
            voted_for: None,
            watermark: (0, 0),
            topology,
        };
        Self::restore(id, state, Vec::new())
    }

    #[must_use]
    pub fn restore(id: &str, state: State, log: Vec<Entry<T>>) -> Self {
        Self {
            id: id.to_owned(),
            state,
            log,
            volatile: Volatile::default(),
        }
    }

    pub fn restart(&mut self) {
        self.volatile = Volatile::default();
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn state(&self) -> &State {
        &self.state
    }

    #[must_use]
    pub fn log(&self) -> &[Entry<T>] {
        &self.log
    }

    #[must_use]
    pub fn commit(&self) -> u64 {
        self.state.commit
    }

    #[must_use]
    pub fn leader(&self) -> &str {
        &self.state.leader
    }

    #[must_use]
    pub fn redirect(&self) -> &str {
        self.volatile
            .redirect
            .as_deref()
            .unwrap_or_else(|| self.leader())
    }

    #[must_use]
    pub fn contested(&self) -> bool {
        self.state.contested
    }

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.state.promised
    }

    #[must_use]
    pub fn authority(&self) -> Option<u64> {
        self.state.leading.then_some(self.state.promised)
    }

    #[must_use]
    pub fn topology(&self) -> &Topology {
        self.log
            .iter()
            .rev()
            .find_map(|entry| match &entry.payload {
                Payload::Topology(topology)
                    if topology.witness.is_some() && entry.index > self.commit() =>
                {
                    None
                }
                Payload::Topology(topology) => Some(topology),
                Payload::Barrier | Payload::Data(_) => None,
            })
            .unwrap_or(&self.state.topology)
    }

    #[must_use]
    pub fn holds(&self, peer: &str) -> bool {
        let tip = self.position().1;
        self.volatile
            .matched
            .get(peer)
            .is_some_and(|held| *held >= tip)
    }

    #[must_use]
    pub fn matched(&self, peer: &str) -> u64 {
        orbist_trace::skip!("Read-only peer replication index for standby status");
        self.volatile.matched.get(peer).copied().unwrap_or(0)
    }

    #[must_use]
    pub fn behind(&self) -> u64 {
        orbist_trace::skip!("Read-only local replication lag for standby status");
        self.state.watermark.1.saturating_sub(self.position().1)
    }

    #[must_use]
    pub fn position(&self) -> (u64, u64) {
        self.log
            .last()
            .map_or((0, 0), |entry| (entry.generation, entry.index))
    }

    fn term_at(&self, index: u64) -> Option<(u64, &str)> {
        match index {
            0 => Some((0, "")),
            _ => self
                .log
                .get(length(index - 1))
                .map(|entry| (entry.generation, entry.writer.as_str())),
        }
    }

    fn check_writable(&self) -> Result<(), Rejection> {
        if !self.state.leading {
            Err(Rejection::NotLeader)
        } else if self.state.contested {
            Err(Rejection::Contested)
        } else {
            Ok(())
        }
    }

    fn push(&mut self, payload: Payload<T>) -> u64 {
        let index = self.position().1 + 1;
        self.log.push(Entry {
            generation: self.state.promised,
            index,
            writer: self.id.clone(),
            payload,
        });
        index
    }

    fn advance(&mut self) {
        if self.check_writable().is_err() {
            return;
        }
        let topology = self.topology();
        let own = usize::from(topology.holds_data(&self.id));
        let commit = self
            .log
            .iter()
            .rev()
            .take_while(|entry| entry.index > self.state.commit)
            .filter(|entry| entry.generation == self.state.promised)
            .find(|entry| {
                let others = self
                    .volatile
                    .matched
                    .iter()
                    .filter(|(node, held)| topology.holds_data(node) && **held >= entry.index)
                    .count();
                others + own >= topology.copies_needed()
            })
            .map(|entry| entry.index);
        if let Some(commit) = commit {
            self.state.commit = commit;
        }
    }

    pub fn propose(&mut self, data: T) -> Result<u64, Rejection> {
        self.check_writable()?;
        let index = self.push(Payload::Data(data));
        self.advance();
        Ok(index)
    }

    pub fn readmit(&mut self, node: &str) -> Result<u64, Rejection> {
        self.check_writable()?;
        let mut topology = self.topology().clone();
        if topology.holds_data(node) {
            return Ok(self.position().1);
        }
        if topology.witness.is_some() || node.is_empty() || topology.data_voters.len() >= 3 {
            return Err(Rejection::Blocked(PromotionBlock::InvalidTopology));
        }
        topology.data_voters.push(node.to_owned());
        self.volatile.matched.remove(node);
        let index = self.push(Payload::Topology(topology));
        self.advance();
        Ok(index)
    }

    fn pending_witness(&self) -> bool {
        self.log
            .iter()
            .rev()
            .take_while(|e| e.index > self.commit())
            .any(|entry| matches!(&entry.payload,Payload::Topology(t) if t.witness.is_some()))
    }

    pub fn appoint_witness(&mut self, node: &str) -> Result<u64, Rejection> {
        self.check_writable()?;
        let mut topology = self.topology().clone();
        if node.is_empty()
            || self.pending_witness()
            || topology.data_voters.len() != COPIES_WITH_STANDBY
            || topology.holds_data(node)
        {
            return Err(Rejection::Blocked(PromotionBlock::InvalidTopology));
        }
        topology.witness = Some(node.to_owned());
        let index = self.push(Payload::Topology(topology));
        self.advance();
        Ok(index)
    }

    #[must_use]
    pub fn append_for(&self, peer: &str) -> Option<Append<T>> {
        if !self.state.leading || peer == self.id || !self.topology().holds_data(peer) {
            return None;
        }
        let after = self
            .volatile
            .next
            .get(peer)
            .copied()
            .unwrap_or(self.state.commit);
        let (after_generation, after_writer) = self.term_at(after)?;
        Some(Append {
            generation: self.state.promised,
            leader: self.id.clone(),
            after,
            after_generation,
            after_writer: after_writer.to_owned(),
            entries: self
                .log
                .get(length(after)..)?
                .iter()
                .take(APPEND_BATCH)
                .cloned()
                .collect(),
            commit: self.state.commit,
            committed: (self.term_at(self.state.commit)?.0, self.state.commit),
            witness: self.topology().witness.clone(),
        })
    }

    pub fn on_append(&mut self, append: Append<T>) -> AppendReply {
        orbist_trace::skip!("Pure consensus transition, replica adds local phone route");
        let generation = append.generation;
        let outcome = self.receive(append);
        AppendReply {
            phone_route: None,
            node: self.id.clone(),
            generation,
            outcome,
        }
    }

    #[must_use]
    pub fn watermark_for(&self, peer: &str) -> Option<Watermark> {
        if !self.state.leading || self.topology().witness.as_deref() != Some(peer) {
            return None;
        }
        Some(Watermark {
            leader: self.id.clone(),
            topology: self.topology().clone(),
            generation: self.generation(),
            committed: (self.term_at(self.commit())?.0, self.commit()),
        })
    }

    pub fn observe_watermark(&mut self, mark: &Watermark) -> bool {
        if mark.topology.witness.as_deref() != Some(&self.id)
            || !mark.topology.holds_data(&mark.leader)
            || mark.generation < self.generation()
            || self.topology().holds_data(&self.id)
        {
            return false;
        }
        if mark.generation > self.generation() {
            self.state.voted_for = None;
        }
        self.state.promised = mark.generation;
        self.state.watermark = self.state.watermark.max(mark.committed);
        self.state.topology.clone_from(&mark.topology);
        true
    }

    fn receive(&mut self, append: Append<T>) -> Copied {
        if self.topology().witness.as_deref() == Some(&self.id) {
            return Copied::Witnessed;
        }
        if append.generation == self.state.promised
            && self.state.leading
            && append.leader != self.id
        {
            self.state.contested = true;
            return Copied::Rival;
        }
        if append.generation < self.state.promised {
            return Copied::Stale {
                leader: self.state.leader.clone(),
                promised: self.state.promised,
            };
        }
        self.state.promised = append.generation;
        self.volatile.redirect = None;
        self.state.leader = append.leader;
        self.state.leading = false;
        self.state.contested = false;
        if append.witness.as_deref() == Some(self.id.as_str()) {
            self.state.topology.witness = append.witness;
            self.state.watermark = self.state.watermark.max(append.committed);
            return Copied::Witnessed;
        }
        let expected = (append.after_generation, append.after_writer.as_str());
        if self.term_at(append.after) != Some(expected) {
            self.state.current = false;
            return Copied::Mismatch {
                commit: self.state.commit,
            };
        }
        let mut last = append.after;
        for entry in append.entries {
            last = entry.index;
            if self.term_at(entry.index) != Some((entry.generation, entry.writer.as_str())) {
                self.log.truncate(length(entry.index - 1));
                self.log.push(entry);
            }
        }
        self.state.current = last >= append.commit;
        self.state.commit = self.state.commit.max(append.commit.min(last));
        Copied::Through(last)
    }

    pub fn on_append_reply(&mut self, reply: &AppendReply) -> Result<(), Rejection> {
        if reply.generation != self.state.promised || !self.state.leading {
            return Ok(());
        }
        match reply.outcome {
            Copied::Rival => {
                self.state.contested = true;
                return Err(Rejection::Contested);
            }
            Copied::Stale {
                promised,
                ref leader,
            } => {
                if !leader.is_empty() {
                    self.volatile.redirect = Some(leader.clone());
                }
                self.state.promised = promised.max(self.state.promised);
                self.state.leading = false;
                return Err(Rejection::NotLeader);
            }
            Copied::Mismatch { commit } => {
                self.volatile.next.insert(reply.node.clone(), commit);
            }
            Copied::Through(last) => {
                let matched = self.volatile.matched.entry(reply.node.clone()).or_default();
                *matched = last.max(*matched);
                self.volatile.next.insert(reply.node.clone(), *matched);
                self.advance();
            }
            Copied::Witnessed => {}
        }
        Ok(())
    }

    pub fn campaign(&mut self, floor: u64) -> Result<VoteRequest, Rejection> {
        if self.state.leading {
            return Err(Rejection::AlreadyLeading);
        }
        let topology = self.topology();
        if !topology.holds_data(&self.id) {
            return Err(Rejection::Blocked(PromotionBlock::IneligibleCandidate));
        }
        if self.pending_witness() {
            return Err(Rejection::Unreplicated);
        }
        match topology.voters() {
            0 | 1 => return Err(Rejection::Blocked(PromotionBlock::MajorityRequired)),
            2 => {
                return Err(Rejection::Blocked(
                    PromotionBlock::HandoffOrManualRecoveryRequired,
                ));
            }
            _ => {}
        }
        let generation = self
            .state
            .promised
            .max(floor)
            .checked_add(1)
            .ok_or(Rejection::Blocked(PromotionBlock::StaleEpoch))?;
        self.state.promised = generation;
        self.state.contested = false;
        self.volatile.campaign = Some(generation);
        self.volatile.votes = BTreeSet::from([self.id.clone()]);
        Ok(VoteRequest {
            topology: Some(self.topology().clone()),
            candidate: self.id.clone(),
            generation,
            position: self.position(),
        })
    }

    pub fn on_vote(&mut self, request: &VoteRequest) -> VoteReply {
        let ballot = if self.pending_witness()
            || (self.topology().witness.is_some()
                && request.topology.as_ref() != Some(self.topology()))
            || !self.topology().holds_data(&request.candidate)
            || !self.topology().votes(&self.id)
            || request.generation < self.state.promised
        {
            Ballot::Refused
        } else if request.generation == self.state.promised
            && self.topology().witness.as_deref() == Some(&self.id)
            && self.state.voted_for.as_ref() == Some(&request.candidate)
        {
            Ballot::Granted
        } else if request.generation == self.state.promised {
            Ballot::Refused
        } else if request.position.1 < self.state.watermark.1
            || request.position < self.position().max(self.state.watermark)
        {
            Ballot::Behind
        } else {
            self.state.promised = request.generation;
            if self.topology().witness.as_deref() == Some(&self.id) {
                self.state.voted_for = Some(request.candidate.clone());
            }
            self.state.leading = false;
            self.state.contested = false;
            Ballot::Granted
        };
        VoteReply {
            node: self.id.clone(),
            generation: request.generation,
            ballot,
        }
    }

    pub(crate) fn verified_reply(&self, peer: &str, reply: &VoteReply) -> bool {
        peer == reply.node && self.topology().votes(peer) && reply.generation == self.generation()
    }

    pub fn on_vote_reply(&mut self, reply: &VoteReply) -> Result<bool, Rejection> {
        let open = self.volatile.campaign == Some(self.state.promised)
            && reply.generation == self.state.promised
            && !self.state.leading;
        if !open || reply.ballot != Ballot::Granted || !self.topology().votes(&reply.node) {
            return Ok(false);
        }
        self.volatile.votes.insert(reply.node.clone());
        if self.volatile.votes.len() * 2 <= self.topology().voters() {
            return Ok(false);
        }
        let votes: Vec<String> = self.volatile.votes.iter().cloned().collect();
        let ballot: Vec<&str> = votes.iter().map(String::as_str).collect();
        self.admit(
            reply.generation - 1,
            reply.generation,
            self.state.current,
            true,
            PromotionAuthorization::VerifiedVotes(&ballot),
        )?;
        self.lead(reply.generation);
        Ok(true)
    }

    pub fn fence(&mut self, generation: u64) -> Result<FenceReceipt, Rejection> {
        if generation <= self.state.promised {
            return Err(Rejection::Blocked(PromotionBlock::StaleEpoch));
        }
        self.state.promised = generation;
        self.state.leading = false;
        Ok(FenceReceipt {
            node: self.id.clone(),
            generation,
            position: self.position(),
        })
    }

    pub(crate) fn fence_standby(
        &mut self,
        generation: u64,
        successor: String,
        position: (u64, u64),
    ) -> Option<FenceReceipt> {
        orbist_trace::skip!("Replica step records durable changes of authority");
        if self.topology().witness.is_some()
            || self.topology().data_voters.len() != 2
            || successor == self.id
            || !self.topology().holds_data(&successor)
            || self.position() != position
            || self.check_writable().is_err()
        {
            return None;
        }
        let receipt = self.fence(generation).ok()?;
        self.state.leader = successor;
        self.volatile.redirect = None;
        Some(receipt)
    }

    pub fn take_over(
        &mut self,
        takeover: Takeover,
        fence: Option<&Fence>,
    ) -> Result<u64, Rejection> {
        match (takeover, fence) {
            (Takeover::Manual { confirmed: false }, _) => return Err(Rejection::Unconfirmed),
            (Takeover::Planned, Some(Fence::VerifiedOff) | None) => {
                return Err(Rejection::Blocked(PromotionBlock::PriorLeaderUnfenced));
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
        self.admit(previous, generation, current, fenced, authorization)?;
        self.state.promised = generation;
        if takeover != Takeover::Planned {
            let mut topology = self.topology().clone();
            topology.data_voters.retain(|voter| *voter != prior);
            topology.witness = None;
            self.push(Payload::Topology(topology));
        }
        self.lead(generation);
        Ok(generation)
    }

    pub fn release(&mut self, target: &str) -> Result<FenceReceipt, Rejection> {
        self.check_writable()?;
        if !self.topology().holds_data(target) {
            return Err(Rejection::Blocked(PromotionBlock::IneligibleCandidate));
        }
        let held = self.volatile.matched.get(target).copied().unwrap_or(0);
        if held < self.position().1 {
            return Err(Rejection::Unreplicated);
        }
        self.fence(self.state.promised + 1)
    }

    pub fn accept_handoff(&mut self, receipt: &FenceReceipt) -> Result<u64, Rejection> {
        if self.topology().voters() <= COPIES_WITH_STANDBY {
            return self.take_over(Takeover::Planned, Some(&Fence::Receipt(receipt.clone())));
        }
        if receipt.node != self.state.leader {
            return Err(Rejection::Blocked(PromotionBlock::PriorLeaderUnfenced));
        }
        let votes = [receipt.node.clone(), self.id.clone()];
        let ballot: Vec<&str> = votes.iter().map(String::as_str).collect();
        self.admit(
            self.state.promised,
            receipt.generation,
            self.state.current && self.position() >= receipt.position,
            true,
            PromotionAuthorization::VerifiedVotes(&ballot),
        )?;
        self.lead(receipt.generation);
        Ok(receipt.generation)
    }

    pub fn observe_claim(&mut self, generation: u64, claimant: &str) {
        if claimant == self.id {
            return;
        }
        if generation > self.state.promised {
            self.state.promised = generation;
            self.state.leading = false;
        } else if generation == self.state.promised && self.state.leading {
            self.state.contested = true;
        }
    }

    pub fn choose_self(&mut self, loser: &Fence) -> Result<u64, Rejection> {
        if !self.state.contested {
            return Err(Rejection::Blocked(
                PromotionBlock::HandoffOrManualRecoveryRequired,
            ));
        }
        let generation = match loser {
            Fence::Receipt(receipt)
                if receipt.generation > self.state.promised && receipt.node != self.id =>
            {
                receipt.generation
            }
            Fence::Receipt(_) => {
                return Err(Rejection::Blocked(PromotionBlock::PriorLeaderUnfenced));
            }
            Fence::VerifiedOff => self.state.promised + 1,
        };
        self.lead(generation);
        Ok(generation)
    }

    fn admit(
        &self,
        previous: u64,
        generation: u64,
        current: bool,
        fenced: bool,
        authorization: PromotionAuthorization<'_>,
    ) -> Result<(), Rejection> {
        let topology = self.topology();
        let data: Vec<&str> = topology.data_voters.iter().map(String::as_str).collect();
        let committed = CommittedTopology {
            data_voters: &data,
            witness: topology.witness.as_deref(),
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
        admit_promotion(&committed, &evidence).map_err(Rejection::Blocked)
    }

    fn lead(&mut self, generation: u64) {
        self.state.promised = generation;
        self.state.leading = true;
        self.state.contested = false;
        self.state.leader.clone_from(&self.id);
        self.volatile = Volatile::default();
        self.push(Payload::Barrier);
        self.advance();
    }
}
