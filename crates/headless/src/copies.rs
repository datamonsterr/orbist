use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use orbist_engine::work;
use orbist_fleet::Coordinator;
use serde_json::{Value, json};

const DAY_MS: u64 = 86_400_000;
const FILE: &str = "copy-retention.json";

pub(crate) fn now_ms() -> u64 {
    orbist_trace::skip!("Pure wall clock read");
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

pub(crate) fn set_retention(
    home: &Coordinator,
    data: &Path,
    days: Option<u32>,
) -> Result<Value, String> {
    orbist_trace::event!("copies.retention_set", "days": days.map_or(0, u64::from));
    let file = data.join(FILE);
    let Some(days) = days else {
        match std::fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.to_string());
            }
            _ => return Ok(json!({ "removed": [] })),
        }
    };
    std::fs::write(&file, json!({ "days": days }).to_string())
        .map_err(|error| error.to_string())?;
    sweep(home, data, days)
}

pub(crate) fn sweep_saved(home: &Coordinator, data: &Path) {
    orbist_trace::skip!("Each sweep records its cutoff and per-copy outcomes");
    let Ok(bytes) = std::fs::read(data.join(FILE)) else {
        return;
    };
    let Ok(setting) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    if let Some(days) = setting["days"].as_u64().and_then(|n| u32::try_from(n).ok())
        && let Err(error) = sweep(home, data, days)
    {
        orbist_trace::err!("Cannot apply working-file retention: {error}");
    }
}

fn sweep(home: &Coordinator, data: &Path, days: u32) -> Result<Value, String> {
    orbist_trace::skip!("The engine records each copy outcome");
    let cutoff = now_ms().saturating_sub(u64::from(days) * DAY_MS);
    let swept = work::sweep_copies(home, &data.join("copies"), cutoff)
        .map_err(|error| error.to_string())?;
    let removed: Vec<String> = swept
        .into_iter()
        .filter(|entry| entry.removed.is_ok())
        .map(|entry| entry.task)
        .collect();
    Ok(json!({ "removed": removed }))
}
