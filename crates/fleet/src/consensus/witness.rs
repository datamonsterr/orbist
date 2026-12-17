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

pub struct RemoteWitness {
    workspace: String,
    witness_id: String,
    topology: Topology,
    key: Vec<u8>,
    client: std::sync::Arc<dyn CloudWitnessBackend + Send + Sync>,
}

impl RemoteWitness {
    #[must_use]
    pub fn new(
        workspace: impl Into<String>,
        witness_id: impl Into<String>,
        topology: &Topology,
        client: std::sync::Arc<dyn CloudWitnessBackend + Send + Sync>,
    ) -> Self {
        orbist_trace::skip!("Bind provider to the configured workspace and topology");
        Self {
            workspace: workspace.into(),
            witness_id: witness_id.into(),
            topology: topology.clone(),
            key: Vec::new(),
            client,
        }
    }

    #[must_use]
    pub fn with_key(mut self, key: impl Into<Vec<u8>>) -> Self {
        orbist_trace::skip!("Secret witness key material");
        self.key = key.into();
        self
    }
}

impl Follower for RemoteWitness {
    fn id(&self) -> &str {
        orbist_trace::skip!("Read-only configured witness identity");
        &self.witness_id
    }
    fn call(&self, request: Request) -> Option<Reply> {
        orbist_trace::skip!("Provider records each independent vote without logging key material");
        let (topology, candidate, generation, watermark, mark) = match request {
            Request::Vote(req) => (
                req.topology?,
                req.candidate,
                req.generation,
                req.position.1,
                false,
            ),
            Request::Watermark(req) => (
                req.topology,
                req.leader,
                req.generation,
                req.committed.1,
                true,
            ),
            Request::Status => (
                self.topology.clone(),
                self.topology.data_voters.first()?.clone(),
                0,
                0,
                false,
            ),
            _ => return None,
        };
        if self.key.is_empty()
            || topology != self.topology
            || topology.witness.as_ref() != Some(&self.witness_id)
            || !topology.holds_data(&candidate)
        {
            return None;
        }
        let mut voters = topology.data_voters;
        voters.push(self.witness_id.clone());
        let req = BallotRequest {
            workspace: self.workspace.clone(),
            topology: voters,
            candidate,
            generation,
            watermark,
        };
        let signed = req.into_signed(Some(&self.key)).ok()?;
        let vote = self
            .client
            .vote(&signed)
            .ok()?
            .decode(Some(&self.key))
            .ok()?;
        if vote.workspace != self.workspace
            || vote.topology != req.topology
            || vote.witness != self.witness_id
            || vote.generation != generation
        {
            return None;
        }
        if generation == 0 {
            return Some(Reply::Status {
                generation: vote.promised,
            });
        }
        if vote.granted
            && (vote.candidate.as_ref() != Some(&req.candidate)
                || vote.promised != generation
                || vote.watermark != watermark)
        {
            return None;
        }
        if mark {
            return vote.granted.then_some(Reply::Witnessed);
        }
        let ballot = if vote.granted {
            Ballot::Granted
        } else if vote.watermark > watermark {
            Ballot::Behind
        } else {
            Ballot::Refused
        };
        Some(Reply::Vote(VoteReply {
            node: self.witness_id.clone(),
            generation,
            ballot,
        }))
    }
}
