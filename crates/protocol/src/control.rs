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

pub const SETTINGS: &str = "device-settings-v1";
/// Separate settings receipt IDs from update, restart and sign-in orders.
pub const CONFIG_BIT: u64 = 1 << 63;
pub type Values = std::collections::BTreeMap<SettingKey, SettingValue>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingKey {
    Routing,
    Integrations,
    VaultReference,
    Panels,
    Observe,
    ProjectIsolation,
    Preset,
    Cap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingValue {
    On,
    Off,
    Balanced,
    Quiet,
    DeviceVault,
    AccountVault,
    One,
    Two,
}

impl SettingKey {
    #[must_use]
    pub fn choices(self) -> [SettingValue; 2] {
        use SettingValue::{Balanced, Off, On, One, Quiet, Two};
        orbist_trace::skip!("Static allowlist shared by picker and installer");
        match self {
            Self::VaultReference => [SettingValue::DeviceVault, SettingValue::AccountVault],
            Self::Preset => [Balanced, Quiet],
            Self::Cap => [One, Two],
            Self::Routing
            | Self::Integrations
            | Self::Panels
            | Self::Observe
            | Self::ProjectIsolation => [Off, On],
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
    pub fn pending(&self) -> bool {
        orbist_trace::skip!("Read-only receipt comparison");
        self.desired != self.applied
    }
}
