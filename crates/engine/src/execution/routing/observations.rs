use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{NodeKey, PeerIdentity};
use orbist_routing::availability::{AvailabilityObservation, AwakeLog, HostAvailability};
use serde::{Deserialize, Serialize};

use super::{
    Blocked, Doubt, TELEMETRY_FRESH_SECS, TELEMETRY_PROTOCOL, TelemetryReport, capacity, doubt_key,
    identified, store, telemetry_key,
};
use crate::journal;

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct WorkerPressure {
    pub agents: u32,
    pub builds: u32,
    pub queued_agents: u32,
    pub queued_builds: u32,
    pub setup_agents: u32,
    pub setup_builds: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerObservation {
    pub report: TelemetryReport,
    pub pressure: WorkerPressure,
    pub availability: HostAvailability,
}

pub fn observe_worker(
    journal: &mut impl Durable,
    node: &NodeKey,
    report: TelemetryReport,
    pressure: WorkerPressure,
    learn: bool,
) -> Result<WorkerObservation, ReplicaError> {
    orbist_trace::event!("worker.observed", "node": node.0.to_string(), "learn": learn);
    let key = format!("awake/{}", node.0);
    let previous = journal::read::<AwakeLog>(journal, &key)?;
    let availability = if learn {
        let now = report.observed_at.saturating_mul(1000);
        let mut log = previous.unwrap_or_else(|| AwakeLog::new(now));
        log.observe(now);
        store(journal, key, &log)?;
        log.classify(now)
    } else {
        if previous.is_some() {
            journal.record(&[journal::delete(key)])?;
        }
        HostAvailability::Learning
    };
    Ok(WorkerObservation {
        report,
        pressure,
        availability,
    })
}

pub(super) fn observation_key(node: &NodeKey) -> String {
    orbist_trace::skip!("Pure journal key formatter for worker observations");
    format!("worker-observation/{}", node.0)
}

#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub observation: WorkerObservation,
    pub agents: u32,
    pub builds: u32,
}

pub fn report_telemetry(
    journal: &mut impl Durable,
    home: &Coordinator,
    peer: &PeerIdentity,
    report: &TelemetryReport,
    now: u64,
) -> Result<(), Blocked> {
    orbist_trace::event!("worker.telemetry_reported", "node": peer.node_key.0.to_string());
    report_worker(
        journal,
        home,
        peer,
        &WorkerObservation {
            report: report.clone(),
            pressure: WorkerPressure::default(),
            availability: HostAvailability::Learning,
        },
        now,
    )
}

pub fn report_worker(
    journal: &mut impl Durable,
    home: &Coordinator,
    peer: &PeerIdentity,
    observation: &WorkerObservation,
    now: u64,
) -> Result<(), Blocked> {
    orbist_trace::event!("worker.observation_reported", "node": peer.node_key.0.to_string());
    identified(home, peer).map_err(Blocked::Distrusted)?;
    let node = &peer.node_key;
    let report = &observation.report;
    let key = observation_key(node);
    let previous = journal::read::<Snapshot>(journal, &key)?;
    let doubt = if report.protocol != TELEMETRY_PROTOCOL {
        Some(Doubt::Incompatible)
    } else if now
        .checked_sub(report.observed_at)
        .is_none_or(|age| age > TELEMETRY_FRESH_SECS)
    {
        Some(Doubt::Stale)
    } else {
        None
    };
    if let Some(doubt) = doubt {
        store(journal, doubt_key(node), &doubt)?;
        return Err(Blocked::Distrusted(doubt));
    }
    if previous.is_some_and(|old| old.observation.report.observed_at > report.observed_at) {
        return Err(Blocked::Distrusted(Doubt::Stale));
    }
    let machine = home.member_name(node).unwrap_or(&peer.device_name);
    let load = super::load(&super::reservations(journal)?, machine);
    let snapshot = Snapshot {
        observation: observation.clone(),
        agents: load.agents,
        builds: load.builds,
    };
    journal.record(&[
        journal::put(key, &snapshot)?,
        journal::put(telemetry_key(node), &report.telemetry)?,
        journal::delete(doubt_key(node)),
    ])?;
    if let Some(name) = home.member_name(node) {
        let capacity = capacity(journal, name)?;
        if let Some(sample) =
            crate::health::remote_sample(&report.telemetry, &capacity, report.observed_at)
            && let Some(device) =
                crate::health::Device::authorized(node, std::slice::from_ref(node))
        {
            device.receive(journal, sample, now)?;
        }
    }
    Ok(())
}

impl WorkerObservation {
    pub(super) fn uptime(&self) -> AvailabilityObservation {
        orbist_trace::skip!("Pure conversion of an observation into uptime data");
        AvailabilityObservation::new(
            self.availability,
            self.report.observed_at.saturating_mul(1000),
        )
    }
}
