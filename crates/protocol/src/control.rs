use serde::{Deserialize, Serialize};

pub const DEVICE_RESTART: &str = "device-restart";
pub const DEVICE_CONTROL: &str = "device-control";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceControl {
    Restart,
    Update { version: String },
    Reclaim { target: u64 },
    LimitConcurrency { limit: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlOrder {
    pub id: u64,
    pub action: DeviceControl,
}
