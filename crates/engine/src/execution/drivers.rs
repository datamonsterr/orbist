use std::{path::Path, process::Command};

use orbist_fleet::{Coordinator, Durable, ReplicaError};
use orbist_protocol::{DriverReport, PeerIdentity};
use serde::{Deserialize, Serialize};

use super::{
    Harness, Offer, Programs,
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
pub fn discover(programs: &Programs) -> Vec<Installed> {
    Harness::ALL
        .into_iter()
        .filter_map(|harness| {
            let (program, _) = driver_command(harness)?;
            let version = version_of(&programs.resolve(program)?)?;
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

const DRIVERS: &str = "drivers/";

fn key(machine: &str) -> String {
    format!("{DRIVERS}{machine}")
}

#[must_use]
pub fn reports(found: &[Installed]) -> Vec<DriverReport> {
    found
        .iter()
        .filter_map(|installed| {
            let (command, _) = driver_command(installed.harness)?;
            Some(DriverReport {
                command: command.to_owned(),
                version: installed.version.clone(),
            })
        })
        .collect()
}

fn known(report: &DriverReport) -> Option<Installed> {
    let harness = Harness::ALL.into_iter().find(|harness| {
        driver_command(*harness).is_some_and(|(command, _)| command == report.command)
    })?;
    Some(Installed {
        harness,
        version: report.version.clone(),
    })
}

pub fn record_reported(home: &mut Coordinator) -> Result<(), ReplicaError> {
    let reported: Vec<(PeerIdentity, Vec<Installed>)> = home
        .driver_reports()
        .map(|(peer, reports)| (peer.clone(), reports.iter().filter_map(known).collect()))
        .collect();
    for (peer, found) in reported {
        let machine = key(&peer.device_name);
        let held: Option<Vec<Installed>> = journal::get(home, &machine)?;
        if identified(home, &peer).is_ok() && held.as_ref() != Some(&found) {
            let change = journal::put(machine, &found)?;
            home.commit_with(None, &[change])
                .map_err(|_| ReplicaError::Unreplicated)?;
        }
    }
    Ok(())
}

pub fn discoveries(home: &Coordinator) -> Result<Vec<(String, Vec<Installed>)>, ReplicaError> {
    Ok(journal::entries::<Vec<Installed>>(home, DRIVERS)?
        .into_iter()
        .map(|(key, found)| (key[DRIVERS.len()..].to_owned(), found))
        .collect())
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
