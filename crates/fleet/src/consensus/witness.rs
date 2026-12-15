use super::{Node, Topology};
use crate::{Follower, ReplicaError, Reply, Request, durable::put};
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
