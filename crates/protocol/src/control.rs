use serde::{Deserialize, Serialize};

pub const DEVICE_RESTART: &str = "device-restart";
pub const DEVICE_CONTROL: &str = "device-control";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum DeviceControl {
    Restart,
    Configure { values: Values },
    SignInCodex,
    Update { version: String },
    Reclaim { target: u64 },
    LimitConcurrency { limit: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlOrder {
    pub id: u64,
    pub action: DeviceControl,
}

pub const SETTINGS: &str = "device-settings-v2";
pub const DEFAULT_WORKER_SLOTS: u32 = 1;
pub const CONFIG_BIT: u64 = 1 << 63;
pub type Values = std::collections::BTreeMap<SettingKey, SettingValue>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingKey {
    Preset,
    Cap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingValue {
    Balanced,
    Background,
    One,
    Two,
}

impl SettingKey {
    #[must_use]
    pub fn choices(self) -> [SettingValue; 2] {
        use SettingValue::{Background, Balanced, One, Two};
        orbist_trace::skip!("Static allowlist shared by picker and installer");
        match self {
            Self::Preset => [Balanced, Background],
            Self::Cap => [One, Two],
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSettings {
    pub desired: u64,
    pub applied: u64,
    pub values: Values,
    pub installed: Values,
    pub failed: bool,
}
impl DeviceSettings {
    #[must_use]
    pub fn agent_cap(&self) -> Option<u32> {
        orbist_trace::skip!("Only verified concurrency settings constrain admission");
        match self.installed.get(&SettingKey::Cap) {
            Some(SettingValue::One) => Some(1),
            Some(SettingValue::Two) => Some(2),
            _ => None,
        }
    }

    #[must_use]
    pub fn pending(&self) -> bool {
        orbist_trace::skip!("Read-only receipt comparison");
        self.desired != self.applied
    }
}
