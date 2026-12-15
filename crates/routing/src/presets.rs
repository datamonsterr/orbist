use crate::{Admission, ResourceBudget};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Preset {
    #[default]
    Dedicated,
    Balanced,
    Background,
    Paused,
}

impl Preset {
    fn share_percent(self) -> u64 {
        match self {
            Self::Dedicated => 100,
            Self::Balanced => 75,
            Self::Background => 50,
            Self::Paused => 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Dimension {
    pub used: u64,
    pub total: u64,
    pub cap: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub struct Reading {
    pub preset: Preset,
    pub cpu: Dimension,
    pub ram: Dimension,
    pub disk: Dimension,
    pub network: Dimension,
    pub gpu: Dimension,
    pub battery_percent: Option<u8>,
    pub celsius: u8,
    pub hour: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub min_battery_percent: u8,
    pub max_celsius: u8,
    pub hours: Option<(u8, u8)>,
}

impl Limits {
    fn open_at(self, hour: u8) -> bool {
        match self.hours {
            None => true,
            Some((from, until)) if from <= until => from <= hour && hour < until,
            Some((from, until)) => from <= hour || hour < until,
        }
    }
}

fn budget(preset: Preset, dimension: Dimension) -> ResourceBudget {
    let limit = dimension
        .cap
        .map_or(dimension.total, |cap| cap.min(dimension.total));
    let ceiling = limit.saturating_mul(preset.share_percent()) / 100;
    ResourceBudget {
        used: dimension.used,
        limit,
        headroom: ceiling.saturating_sub(dimension.used),
    }
}

#[must_use]
pub fn admission(reading: &Reading, limits: &Limits) -> Admission {
    let preset = reading.preset;
    Admission {
        paused: preset == Preset::Paused,
        battery_blocked: reading
            .battery_percent
            .is_some_and(|percent| percent < limits.min_battery_percent),
        thermal_blocked: reading.celsius > limits.max_celsius,
        outside_schedule: !limits.open_at(reading.hour),
        cpu: budget(preset, reading.cpu),
        ram: budget(preset, reading.ram),
        disk: budget(preset, reading.disk),
        network: budget(preset, reading.network),
        gpu: budget(preset, reading.gpu),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pressure {
    pub free_mib: u64,
    pub agent_limit: u32,
    pub build_limit: u32,
    pub agents: u32,
    pub builds: u32,
    pub battery_percent: Option<u8>,
    pub min_battery: u8,
    pub celsius: u8,
    pub max_celsius: u8,
}

impl Pressure {
    pub fn constrain(self, worker: &mut crate::Worker<'_>) {
        let a = &mut worker.admission;
        a.ram.headroom = a.ram.headroom.min(self.free_mib);
        a.battery_blocked |= self
            .battery_percent
            .is_some_and(|pct| pct < self.min_battery || pct > 100);
        a.thermal_blocked |= self.celsius > self.max_celsius;
        worker.agent_slots.capacity = worker.agent_slots.capacity.min(self.agent_limit);
        worker.build_slots.capacity = worker.build_slots.capacity.min(self.build_limit);
        worker.agent_slots.active = worker.agent_slots.active.max(self.agents);
        worker.build_slots.active = worker.build_slots.active.max(self.builds);
    }
}
