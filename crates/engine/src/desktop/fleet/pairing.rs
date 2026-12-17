use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use orbist_fleet::{Coordinator, Liveness, ReplicaError};
use orbist_protocol::{
    NodeKey, Role, Timestamp,
    cloud::Profile,
    fleet::{PairingStatus, PairingView},
};
use serde::{Deserialize, Serialize};

use crate::journal;

const PAIRING_KEY: &str = "desktop/pairing";
const OFFER_TTL_MS: u64 = 5 * 60 * 1_000;
const WORDS: [&str; 16] = [
    "amber", "brisk", "cedar", "comet", "dune", "fern", "harbor", "lumen", "misty", "orbit",
    "otter", "pine", "quiet", "signal", "solar", "void",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PairingRecord {
    offer_id: [u8; 32],
    offer_hex: String,
    device_name: String,
    profile: Profile,
    expires_at_ms: u64,
    join_command: String,
    compare_phrase: String,
    revoked: bool,
    paired_node: Option<NodeKey>,
    #[serde(default)]
    token_file: Option<String>,
}

fn hex_of(bytes: &[u8]) -> String {
    orbist_trace::skip!("Pure hex encoder for offer identifiers");
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}").ok();
        out
    })
}

fn phrase_for(id: &[u8; 32]) -> String {
    orbist_trace::skip!("Pure deterministic pairing phrase derivation from public offer id");
    let first = WORDS[usize::from(id[0]) % WORDS.len()];
    let second = WORDS[usize::from(id[1]) % WORDS.len()];
    format!("{first} {second}")
}

fn role_for(profile: Profile) -> Role {
    orbist_trace::skip!("Pure profile to fleet role mapping");
    match profile {
        Profile::Personal | Profile::Worker | Profile::Restricted => Role::Worker,
    }
}

fn write_token_file(data: &Path, offer_hex: &str, token: &str) -> Result<String, String> {
    orbist_trace::skip!("Writes a private 0600 pairing token file without tracing its contents");
    let dir = data.join("offers");
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let path = dir.join(format!("{}.token", &offer_hex[..12]));
    let mut options = std::fs::File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&path)
        .and_then(|mut file| file.write_all(token.as_bytes()))
        .map_err(|error| error.to_string())?;
    Ok(path.display().to_string())
}

fn remove_token_file(path: Option<&str>) {
    orbist_trace::skip!("Removes a temporary pairing offer file on cancel or revoke");
    if let Some(path) = path {
        drop(std::fs::remove_file(path));
    }
}

pub fn authorize(
    home: &mut Coordinator,
    data: &Path,
    name: &str,
    profile: Profile,
    fingerprint: Option<&str>,
    now_ms: u64,
) -> Result<PairingView, String> {
    let device_name = name.trim();
    if device_name.is_empty() {
        return Err("Choose a computer name before authorizing.".to_owned());
    }
    if let Some(existing) = journal::get::<PairingRecord>(home, PAIRING_KEY).map_err(super::text)? {
        remove_token_file(existing.token_file.as_deref());
    }
    let expires_at_ms = now_ms.saturating_add(OFFER_TTL_MS);
    let pin = fingerprint
        .map(str::trim)
        .filter(|fp| !fp.is_empty())
        .map(|fp| NodeKey(fp.to_owned()));
    let offer = home
        .issue_offer_to(
            device_name,
            role_for(profile),
            Timestamp(expires_at_ms),
            pin,
        )
        .map_err(super::text)?;
    let token = offer.to_token().map_err(super::text)?;
    let offer_hex = hex_of(&offer.offer_id);
    let token_path = write_token_file(data, &offer_hex, &token)?;
    let join_command =
        format!("orbist --headless worker --name {device_name} --join-file {token_path}");
    let compare_phrase = phrase_for(&offer.offer_id);
    let record = PairingRecord {
        offer_id: offer.offer_id,
        offer_hex: offer_hex.clone(),
        device_name: device_name.to_owned(),
        profile,
        expires_at_ms,
        join_command: join_command.clone(),
        compare_phrase: compare_phrase.clone(),
        revoked: false,
        paired_node: None,
        token_file: Some(token_path),
    };
    super::commit(
        home,
        journal::put(PAIRING_KEY.to_owned(), &record).map_err(super::text)?,
    )
    .map_err(super::text)?;
    orbist_trace::event!("fleet.device_authorized", "device": device_name);
    Ok(PairingView {
        offer_id: offer_hex,
        device_name: device_name.to_owned(),
        profile,
        status: PairingStatus::Waiting,
        expires_at_ms,
        join_command,
        compare_phrase,
        progress: format!("Waiting for {device_name}"),
    })
}

pub fn cancel(home: &mut Coordinator, offer_id: &str) -> Result<(), String> {
    let Some(mut record) = journal::get::<PairingRecord>(home, PAIRING_KEY).map_err(super::text)?
    else {
        return Ok(());
    };
    if !offer_id.is_empty() && record.offer_hex != offer_id {
        return Err("Pairing offer no longer active.".to_owned());
    }
    let _ = home.revoke_offer(&record.offer_id).ok();
    remove_token_file(record.token_file.take().as_deref());
    orbist_trace::event!("fleet.pairing_cancelled");
    super::commit(home, journal::delete(PAIRING_KEY.to_owned())).map_err(super::text)
}

pub fn revoke(home: &mut Coordinator, target: &str) -> Result<(), String> {
    let mut record = journal::get::<PairingRecord>(home, PAIRING_KEY).map_err(super::text)?;
    if let Some(node) = super::resolve_member(home, target).or_else(|| {
        record
            .as_ref()
            .and_then(|rec| home.offer_used_by(&rec.offer_id).cloned())
    }) {
        home.revoke(&node)
            .map_err(|refusal| format!("{refusal:?}"))?;
    } else if let Some(rec) = &record {
        let _ = home.revoke_offer(&rec.offer_id).ok();
    }
    if let Some(ref mut rec) = record {
        remove_token_file(rec.token_file.take().as_deref());
        rec.revoked = true;
        super::commit(
            home,
            journal::put(PAIRING_KEY.to_owned(), rec).map_err(super::text)?,
        )
        .map_err(super::text)?;
    }
    orbist_trace::event!("fleet.pairing_revoked");
    Ok(())
}

pub fn view(home: &Coordinator, now_ms: u64) -> Result<Option<PairingView>, ReplicaError> {
    orbist_trace::skip!("Read-only projection of active pairing offer state");
    let Some(record) = journal::get::<PairingRecord>(home, PAIRING_KEY)? else {
        return Ok(None);
    };
    let paired_node = record
        .paired_node
        .as_ref()
        .or_else(|| home.offer_used_by(&record.offer_id));
    let (status, progress) = if record.revoked
        || paired_node
            .and_then(|node| home.status(node, Timestamp(now_ms)))
            .is_some_and(|status| status.liveness == Liveness::Revoked)
    {
        (PairingStatus::Revoked, "Access revoked".to_owned())
    } else if paired_node.is_some() {
        (
            PairingStatus::Paired,
            format!("Paired and verified ({})", record.device_name),
        )
    } else if now_ms >= record.expires_at_ms {
        (PairingStatus::Expired, "Pairing code expired".to_owned())
    } else {
        (
            PairingStatus::Waiting,
            format!("Waiting for {}", record.device_name),
        )
    };
    Ok(Some(PairingView {
        offer_id: record.offer_hex,
        device_name: record.device_name,
        profile: record.profile,
        status,
        expires_at_ms: record.expires_at_ms,
        join_command: record.join_command,
        compare_phrase: record.compare_phrase,
        progress,
    }))
}
