use super::{Ballot, Node, Topology, VoteReply};
use crate::{Follower, ReplicaError, Reply, Request, durable::put};
use orbist_cloud::{BallotRequest, Witness as CloudWitnessBackend};
use orbist_domain::recovery::PromotionBlock;
use orbist_store::{Scope, Store};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    workspace: String,
    topology: Topology,
    promised: u64,
    candidate: Option<String>,
    committed: (u64, u64),
}
pub struct CloudWitness {
    workspace: String,
    id: String,
    inner: Mutex<(Store, Node<()>)>,
}
impl CloudWitness {
    pub fn open(
        mut store: Store,
        workspace: &str,
        topology: &Topology,
    ) -> Result<Self, ReplicaError> {
        let invalid = || ReplicaError::Blocked(PromotionBlock::InvalidTopology);
        let id = topology.witness.as_ref().ok_or_else(invalid)?;
        let [a, b] = topology.data_voters.as_slice() else {
            return Err(invalid());
        };
        if [a.as_str(), b, id, workspace]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 256)
            || a == b
            || topology.holds_data(id)
        {
            return Err(invalid());
        }
        let mut node = Node::new(id, topology.clone());
        let records = store.records(Scope::Consensus)?;
        match records.as_slice() {
            [] => Self::persist(&mut store, workspace, &node)?,
            [held] if held.key == "witness-v1" => {
                let saved: Record = serde_json::from_value(held.value.clone())?;
                if saved.workspace != workspace || saved.topology != *topology {
                    return Err(invalid());
                }
                node.state.promised = saved.promised;
                node.state.voted_for = saved.candidate;
                node.state.watermark = saved.committed;
            }
            _ => return Err(invalid()),
        }
        Ok(Self {
            workspace: workspace.to_owned(),
            id: id.clone(),
            inner: Mutex::new((store, node)),
        })
    }
    fn persist(store: &mut Store, workspace: &str, node: &Node<()>) -> Result<(), ReplicaError> {
        let ballot = Record {
            workspace: workspace.to_owned(),
            topology: node.topology().clone(),
            promised: node.generation(),
            candidate: node.state.voted_for.clone(),
            committed: node.state.watermark,
        };
        Ok(store.apply(&[put(Scope::Consensus, "witness-v1", &ballot, 0)?])?)
    }
    pub fn channel<'a>(
        &'a self,
        workspace: &'a str,
        authenticated_peer: &'a str,
    ) -> impl Follower + 'a {
        Channel {
            service: self,
            workspace,
            peer: authenticated_peer,
        }
    }
}
struct Channel<'a> {
    service: &'a CloudWitness,
    workspace: &'a str,
    peer: &'a str,
}
impl Follower for Channel<'_> {
    fn id(&self) -> &str {
        &self.service.id
    }
    fn call(&self, request: Request) -> Option<Reply> {
        if self.workspace != self.service.workspace {
            return None;
        }
        let mut guard = self.service.inner.lock().ok()?;
        let (store, node) = &mut *guard;
        if !node.topology().holds_data(self.peer) {
            return None;
        }
        let mut next = node.clone();
        let result = match request {
            Request::Status => {
                return Some(Reply::Status {
                    generation: node.generation(),
                });
            }
            Request::Vote(v)
                if v.candidate == self.peer && v.topology.as_ref() == Some(node.topology()) =>
            {
                Reply::Vote(next.on_vote(&v))
            }
            Request::Watermark(mark)
                if mark.leader == self.peer
                    && &mark.topology == node.topology()
                    && next.observe_watermark(&mark) =>
            {
                Reply::Witnessed
            }
            _ => return None,
        };
        if next != *node {
            CloudWitness::persist(store, self.workspace, &next).ok()?;
            *node = next;
        }
        Some(result)
    }
}

/// Bridges a provider-agnostic `orbist_cloud::Witness` (such as `OrbistManaged`
/// or `FakeProvider`) into `orbist_fleet::Follower` for quorum voting without
/// allowing the witness to store task data or lead.
pub struct RemoteWitness<'a> {
    workspace: String,
    witness_id: String,
    topology_voters: Vec<String>,
    key: Option<Vec<u8>>,
    client: &'a (dyn CloudWitnessBackend + Send + Sync),
}

impl<'a> RemoteWitness<'a> {
    #[must_use]
    pub fn new(
        workspace: impl Into<String>,
        witness_id: impl Into<String>,
        topology: &Topology,
        client: &'a (dyn CloudWitnessBackend + Send + Sync),
    ) -> Self {
        orbist_trace::skip!("Constructs a Follower adapter over an orbist_cloud Witness backend");
        let mut topology_voters = topology.data_voters.clone();
        if let Some(witness) = &topology.witness {
            topology_voters.push(witness.clone());
        }
        Self {
            workspace: workspace.into(),
            witness_id: witness_id.into(),
            topology_voters,
            key: None,
            client,
        }
    }

    #[must_use]
    pub fn with_key(mut self, key: impl Into<Vec<u8>>) -> Self {
        orbist_trace::skip!("Secret witness key material");
        self.key = Some(key.into());
        self
    }
}

impl Follower for RemoteWitness<'_> {
    fn id(&self) -> &str {
        &self.witness_id
    }

    fn call(&self, request: Request) -> Option<Reply> {
        orbist_trace::event!("fleet.remote_witness_call", "witness": &self.witness_id);
        match request {
            Request::Vote(req) => {
                if self.key.as_ref().is_none_or(Vec::is_empty)
                    || req.topology.as_ref().is_none_or(|t| {
                        t.witness.as_ref() != Some(&self.witness_id)
                            || t.data_voters.as_slice()
                                != &self.topology_voters
                                    [..self.topology_voters.len().saturating_sub(1)]
                    })
                {
                    return None;
                }
                let ballot = BallotRequest {
                    workspace: self.workspace.clone(),
                    topology: self.topology_voters.clone(),
                    candidate: req.candidate.clone(),
                    generation: req.generation,
                    watermark: req.position.1,
                }
                .into_signed(self.key.as_deref())
                .ok()?;
                let reply = self.client.vote(&ballot).ok()?;
                let vote = reply.decode(self.key.as_deref()).ok()?;
                if vote.workspace != self.workspace
                    || vote.witness != self.witness_id
                    || vote.generation != req.generation
                    || (vote.granted
                        && (vote.candidate.as_ref() != Some(&req.candidate)
                            || vote.promised != req.generation
                            || vote.watermark != req.position.1))
                {
                    return None;
                }
                let ballot = if vote.granted {
                    Ballot::Granted
                } else if vote.watermark > req.position.1 {
                    Ballot::Behind
                } else {
                    Ballot::Refused
                };
                Some(Reply::Vote(VoteReply {
                    node: self.witness_id.clone(),
                    generation: req.generation,
                    ballot,
                }))
            }
            Request::Watermark(mark) => {
                let key = self.key.as_deref().filter(|k| !k.is_empty())?;
                let ballot = BallotRequest {
                    workspace: self.workspace.clone(),
                    topology: self.topology_voters.clone(),
                    candidate: mark.leader.clone(),
                    generation: mark.generation,
                    watermark: mark.committed.1,
                }
                .into_signed(Some(key))
                .ok()?;
                let vote = self.client.vote(&ballot).ok()?.decode(Some(key)).ok()?;
                (vote.granted
                    && vote.workspace == self.workspace
                    && vote.witness == self.witness_id
                    && vote.generation == mark.generation
                    && vote.candidate == Some(mark.leader)
                    && vote.watermark == mark.committed.1)
                    .then_some(Reply::Witnessed)
            }
            _ => None,
        }
    }
}
