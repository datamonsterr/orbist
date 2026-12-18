use orbist_engine::execution::{
    Scrubber,
    disclosure::{self, Channel, Outbound, Settings},
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::PhoneDiagnostic;
use orbist_store::{Change, Record, Scope};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::Phone;

const PREFIX: &str = "phone/diagnostic/";
const MAX_HELD: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct QueuedDiagnostic {
    pub pin: String,
    pub grant: String,
    pub event: PhoneDiagnostic,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FlushOutcome {
    pub delivered: usize,
    pub refused: usize,
    pub held: usize,
}

pub(crate) fn validate(event: &PhoneDiagnostic) -> Result<(), &'static str> {
    orbist_trace::skip!("Pure allowlist validation of incoming phone diagnostic fields");
    if event.name.is_empty()
        || event.name.len() > 64
        || !event
            .name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err("invalid diagnostic event name");
    }
    if !matches!(
        event.device.as_str(),
        "iphone" | "ipad" | "android_phone" | "android_tablet"
    ) {
        return Err("invalid diagnostic device");
    }
    if let Some(level) = event.level.as_deref()
        && !matches!(level, "full" | "light" | "lean")
    {
        return Err("invalid diagnostic scene level");
    }
    if event.version.is_empty()
        || event.version.len() > 64
        || !event
            .version
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !byte.is_ascii_whitespace())
    {
        return Err("invalid diagnostic version");
    }
    Ok(())
}

fn entry_key(pin: &str, event: &PhoneDiagnostic) -> String {
    orbist_trace::skip!("Pure deterministic storage key for a phone diagnostic");
    let mut hash = Sha256::new();
    hash.update(pin.as_bytes());
    hash.update(b":");
    hash.update(event.name.as_bytes());
    hash.update(b":");
    hash.update(event.device.as_bytes());
    hash.update(b":");
    hash.update(event.at.to_be_bytes());
    let digest = hash.finalize();
    let suffix = format!(
        "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7]
    );
    format!("{PREFIX}{:020}-{suffix}", event.at)
}

pub(crate) fn list(home: &Coordinator) -> Result<Vec<(String, QueuedDiagnostic)>, ReplicaError> {
    orbist_trace::skip!("Reads queued phone diagnostics from the coordinator store");
    let mut entries = Vec::new();
    for record in home.records(Scope::Engine)? {
        if !record.key.starts_with(PREFIX) {
            continue;
        }
        if let Ok(queued) = serde_json::from_value::<QueuedDiagnostic>(record.value) {
            entries.push((record.key, queued));
        }
    }
    Ok(entries)
}

pub(crate) fn accept(
    home: &mut Coordinator,
    phone: &Phone,
    event: PhoneDiagnostic,
) -> Result<bool, ReplicaError> {
    let existing = list(home)?;
    if existing.len() >= MAX_HELD {
        orbist_trace::event!("phone.diagnostic_dropped", "reason": "full");
        return Ok(false);
    }
    let key = entry_key(&phone.pin, &event);
    let name = event.name.clone();
    let device = event.device.clone();
    let queued = QueuedDiagnostic {
        pin: phone.pin.clone(),
        grant: phone.grant.clone(),
        event,
    };
    let value = serde_json::to_value(&queued).map_err(|_| ReplicaError::Unreplicated)?;
    let record = Record {
        scope: Scope::Engine,
        key,
        updated_at: home.now().0,
        value,
    };
    home.commit_with(None, &[Change::Put(record)])
        .map_err(|_| ReplicaError::Unreplicated)?;
    orbist_trace::event!("phone.diagnostic_queued", "device": device, "name": name);
    Ok(true)
}

pub fn flush(
    home: &mut Coordinator,
    settings: &Settings,
    scrubber: &Scrubber,
    outbound: &mut impl Outbound,
) -> Result<FlushOutcome, ReplicaError> {
    let mut outcome = FlushOutcome::default();
    let mut deletes = Vec::new();
    for (key, queued) in list(home)? {
        let enrolled =
            super::phone(home, &queued.pin)?.is_some_and(|known| known.grant == queued.grant);
        if !enrolled {
            orbist_trace::event!("phone.diagnostic_refused", "reason": "revoked");
            outcome.refused += 1;
            deletes.push(Change::Delete {
                scope: Scope::Engine,
                key,
            });
            continue;
        }
        let fields = Map::from_iter([
            (
                "account".to_owned(),
                Value::from(queued.event.device.clone()),
            ),
            ("provider".to_owned(), Value::from("phone")),
            ("time".to_owned(), Value::from(queued.event.at)),
            ("tokens".to_owned(), Value::from(0_u64)),
        ]);
        let Some(report) = disclosure::prepare(scrubber, settings, Channel::Usage, &fields) else {
            outcome.held += 1;
            continue;
        };
        if disclosure::deliver(report, settings, outbound).is_ok() {
            orbist_trace::event!(
                "phone.diagnostic_delivered",
                "device": queued.event.device,
                "name": queued.event.name
            );
            outcome.delivered += 1;
            deletes.push(Change::Delete {
                scope: Scope::Engine,
                key,
            });
        } else {
            outcome.held += 1;
        }
    }
    if !deletes.is_empty() {
        home.commit_with(None, &deletes)
            .map_err(|_| ReplicaError::Unreplicated)?;
    }
    Ok(outcome)
}
