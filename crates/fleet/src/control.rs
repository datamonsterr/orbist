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
        let id = self.control(node)?.map_or(1, |known| known.order.id + 1);
        let order = ControlOrder { id, action };
        self.save_control(
            node,
            &Controlled {
                order,
                state: ControlState::Waiting,
            },
        )?;
        Ok(id)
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
    ) -> Result<(), ReplicaError> {
        let Some(known) = self.control(node)?.filter(|known| known.order.id == id) else {
            return Ok(());
        };
        let state = failure.map_or(ControlState::Done, ControlState::Failed);
        self.save_control(node, &Controlled { state, ..known })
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
