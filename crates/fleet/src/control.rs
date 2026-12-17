use orbist_protocol::{ControlOrder, DeviceControl, NodeKey};
use orbist_store::Scope;
use serde::{Deserialize, Serialize};

use crate::{Coordinator, ReplicaError, durable::put};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlState {
    Waiting,
    Sent,
    Done,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Controlled {
    pub order: ControlOrder,
    pub state: ControlState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerVersion {
    pub name: String,
    pub state: ControlState,
}

fn key(node: &NodeKey) -> String {
    format!("control/{}", node.0)
}

impl Coordinator {
    pub fn order_control(
        &mut self,
        node: &NodeKey,
        action: DeviceControl,
    ) -> Result<u64, ReplicaError> {
        orbist_trace::event!("fleet.control_ordered", "node": node.0.as_str());
        let id = self.control(node)?.map_or(1, |known| known.order.id + 1);
        let order = ControlOrder { id, action };
        self.save_control(
            node,
            &Controlled {
                order,
                state: ControlState::Waiting,
                outcome: None,
            },
        )?;
        Ok(id)
    }

    pub fn require_worker_version(&mut self, version: &str) -> Result<(), ReplicaError> {
        let wanted = DeviceControl::Update {
            version: version.to_owned(),
        };
        for (node, _) in self.workers() {
            if self
                .control(&node)?
                .is_none_or(|known| known.order.action != wanted)
            {
                self.order_control(&node, wanted.clone())?;
            }
        }
        Ok(())
    }

    pub fn ask_workers_again(&mut self, version: &str) -> Result<(), ReplicaError> {
        let wanted = DeviceControl::Update {
            version: version.to_owned(),
        };
        for (node, _) in self.workers() {
            if self.control(&node)?.is_some_and(|known| {
                known.order.action == wanted
                    && !matches!(known.state, ControlState::Done | ControlState::Waiting)
            }) {
                self.order_control(&node, wanted.clone())?;
            }
        }
        Ok(())
    }

    pub fn worker_versions(&self, version: &str) -> Result<Vec<WorkerVersion>, ReplicaError> {
        let wanted = DeviceControl::Update {
            version: version.to_owned(),
        };
        let mut versions = Vec::new();
        for (node, name) in self.workers() {
            if let Some(known) = self
                .control(&node)?
                .filter(|known| known.order.action == wanted)
            {
                versions.push(WorkerVersion {
                    name,
                    state: known.state,
                });
            }
        }
        Ok(versions)
    }

    pub(crate) fn awaits_update(&self, node: &NodeKey) -> bool {
        self.control(node).ok().flatten().is_some_and(|known| {
            matches!(known.order.action, DeviceControl::Update { .. })
                && known.state != ControlState::Done
        })
    }

    pub fn control(&self, node: &NodeKey) -> Result<Option<Controlled>, ReplicaError> {
        let key = key(node);
        self.records(Scope::Engine)?
            .into_iter()
            .find(|record| record.key == key)
            .map(|record| serde_json::from_value(record.value))
            .transpose()
            .map_err(Into::into)
    }

    pub(crate) fn send_control(&mut self, node: &NodeKey) -> Option<ControlOrder> {
        let waiting = self
            .control(node)
            .ok()
            .flatten()
            .filter(|known| known.state == ControlState::Waiting)?;
        let sent = Controlled {
            state: ControlState::Sent,
            ..waiting
        };
        self.save_control(node, &sent).ok()?;
        Some(sent.order)
    }

    pub(crate) fn settle_control(
        &mut self,
        node: &NodeKey,
        id: u64,
        failure: Option<String>,
        outcome: Option<String>,
    ) -> Result<(), ReplicaError> {
        orbist_trace::event!("fleet.control_settled", "node": node.0.clone(), "id": id, "ok": failure.is_none());
        let Some(known) = self.control(node)?.filter(|known| known.order.id == id) else {
            return Ok(());
        };
        let state = failure.map_or(ControlState::Done, ControlState::Failed);
        self.save_control(
            node,
            &Controlled {
                state,
                outcome,
                ..known
            },
        )
    }

    fn save_control(
        &mut self,
        node: &NodeKey,
        controlled: &Controlled,
    ) -> Result<(), ReplicaError> {
        let change = put(Scope::Engine, &key(node), controlled, 0)?;
        self.commit_with(None, &[change])
            .map_err(|_| ReplicaError::Unreplicated)
    }
}
