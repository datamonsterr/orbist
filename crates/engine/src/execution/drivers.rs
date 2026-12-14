use std::{ffi::OsStr, path::Path, process::Command};

use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::PeerIdentity;
use serde::{Deserialize, Serialize};

use super::{
    Harness, Offer,
    routing::{Doubt, identified},
};
use crate::journal;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub harness: Harness,
    pub version: String,
}

#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    #[error("untrusted machine")]
    Distrusted(Doubt),
    #[error(transparent)]
    Journal(#[from] ReplicaError),
}

#[must_use]
pub fn driver_command(harness: Harness) -> Option<(&'static str, &'static [&'static str])> {
    match harness {
        Harness::Codex => Some(("codex", &["app-server"])),
        Harness::Claude => Some(("claude", &[])),
        Harness::Antigravity => Some(("agy", &["acp"])),
        Harness::Pi => Some(("pi", &[])),
        Harness::Cursor | Harness::Grok => None,
    }
}

#[must_use]
pub fn driver_name(harness: Harness) -> Option<String> {
    driver_command(harness).map(|(program, arguments)| {
        std::iter::once(program)
            .chain(arguments.iter().copied())
            .collect::<Vec<_>>()
            .join(" ")
    })
}

#[must_use]
pub fn discover(search_path: &OsStr) -> Vec<Installed> {
    Harness::ALL
        .into_iter()
        .filter_map(|harness| {
            let (program, _) = driver_command(harness)?;
            let version = std::env::split_paths(search_path)
                .find_map(|directory| version_of(&directory.join(program)))?;
            Some(Installed { harness, version })
        })
        .collect()
}

fn version_of(program: &Path) -> Option<String> {
    let output = Command::new(program).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .map(|line| line.trim().to_owned())
}

fn key(machine: &str) -> String {
    format!("drivers/{machine}")
}

pub fn record_discovery(
    journal: &mut impl Durable,
    home: &Coordinator,
    peer: &PeerIdentity,
    machine: &str,
    found: &[Installed],
) -> Result<(), DiscoveryError> {
    identified(home, peer).map_err(DiscoveryError::Distrusted)?;
    journal.record(&[journal::put(key(machine), &found)?])?;
    Ok(())
}

pub fn discovered(journal: &impl Durable, machine: &str) -> Result<Vec<Installed>, ReplicaError> {
    Ok(journal::read(journal, &key(machine))?.unwrap_or_default())
}

#[must_use]
pub fn native_offer(found: &[Installed], harness: Harness, peer: &PeerIdentity) -> Option<Offer> {
    found
        .iter()
        .any(|installed| installed.harness == harness)
        .then(|| Offer {
            binds_selection: true,
            peer: peer.clone(),
        })
}
