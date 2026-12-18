use orbist_protocol::control::{CONFIG_BIT as CONFIG, DeviceSettings, SettingKey, SettingValue};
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
        orbist_trace::skip!("Dispatch checks the durable setting receipt before offering work");
        let Ok(config) = self.device_settings(node) else {
            return true;
        };
        config.pending()
            || config
                .agent_cap()
                .is_some_and(|cap| self.at_capacity(node, cap as usize))
            || self.control(node).ok().flatten().is_some_and(|known| {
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
        if id & CONFIG != 0 {
            let mut config = self.device_settings(node)?;
            if config.pending() && id == (CONFIG | config.desired) {
                config.failed = failure.is_some();
                if !config.failed {
                    config.applied = config.desired;
                    config.installed.clone_from(&config.values);
                }
                self.save_settings(node, &config)?;
            }
            return Ok(());
        }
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

impl Coordinator {
    pub fn device_settings(&self, node: &NodeKey) -> Result<DeviceSettings, ReplicaError> {
        orbist_trace::skip!("Read-only device receipt lookup");
        Ok(self
            .lookup(Scope::Engine, &format!("device-settings/{}", node.0))?
            .map(|mut record| {
                let mut retired = false;
                for field in ["values", "installed"] {
                    if let Some(values) = record
                        .value
                        .get_mut(field)
                        .and_then(serde_json::Value::as_object_mut)
                    {
                        let previous = values.len();
                        values.retain(|key, _| {
                            !matches!(
                                key.as_str(),
                                "routing"
                                    | "integrations"
                                    | "vault_reference"
                                    | "panels"
                                    | "observe"
                                    | "project_isolation"
                            )
                        });
                        retired |= values.len() != previous;
                        if let Some(value) = values.get_mut("preset")
                            && value.as_str() == Some("quiet")
                        {
                            *value = serde_json::json!("background");
                        }
                    }
                }
                let mut config: DeviceSettings = serde_json::from_value(record.value)?;
                if retired && config.pending() && config.values == config.installed {
                    config.applied = config.desired;
                    config.failed = false;
                }
                Ok::<_, serde_json::Error>(config)
            })
            .transpose()?
            .unwrap_or_default())
    }

    fn save_settings(
        &mut self,
        node: &NodeKey,
        config: &DeviceSettings,
    ) -> Result<(), ReplicaError> {
        orbist_trace::event!("device.settings_revision","desired":config.desired,"applied":config.applied);
        let change = put(
            Scope::Engine,
            &format!("device-settings/{}", node.0),
            config,
            0,
        )?;
        self.commit_with(None, &[change])
            .map_err(|_| ReplicaError::Unreplicated)
    }

    pub fn edit_device(
        &mut self,
        node: &NodeKey,
        key: SettingKey,
        value: SettingValue,
        base: u64,
    ) -> Result<DeviceSettings, String> {
        orbist_trace::skip!("save_settings traces committed revisions without values");
        if !key.choices().contains(&value) {
            return Err("unsupported setting".into());
        }
        let mut config = self.device_settings(node).map_err(|e| e.to_string())?;
        if config.desired != base || base >= CONFIG - 1 {
            return Err("Edited elsewhere — review".into());
        }
        config.desired += 1;
        config.failed = false;
        config.values.insert(key, value);
        self.save_settings(node, &config)
            .map_err(|e| e.to_string())?;
        Ok(config)
    }

    pub fn settle_local_settings(
        &mut self,
        revision: u64,
        failure: Option<String>,
    ) -> Result<(), ReplicaError> {
        orbist_trace::skip!("Local installs use the same receipt check as worker reports");
        self.settle_control(
            &self.identity().node_key.clone(),
            CONFIG | revision,
            None,
            failure,
        )
    }
}
