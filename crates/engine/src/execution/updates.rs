mod fleet;
mod host;
mod install;
mod manifest;
mod members;
mod notice;
mod verify;

use orbist_fleet::{Durable, ReplicaError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use fleet::{
    Attestation, Census, Peers, Proposal, ProposalRefusal, UpdateConsent, accept_proposal,
    await_returning, recheck_fleet, roll_fleet,
};
pub use host::{FeedError, HostError, ReleaseHost};
pub use install::{
    InstallError, InstallStep, advance, cancel, recover, scheduled_check, update_now,
};
pub use manifest::{
    Artifact, ArtifactKind, Change, ReleaseChannel, ReleaseManifest, release_version,
};
pub use members::{FleetPeers, MemberStanding, answer_member, is_proposal};
pub use notice::{Upgrade, dismiss_whats_new, whats_new};
pub use verify::Rejection;

use crate::journal;

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error(transparent)]
    Replica(#[from] ReplicaError),
    #[error(transparent)]
    Manifest(#[from] serde_json::Error),
    #[error("update interrupted")]
    Interrupted,
    #[error(transparent)]
    Rejected(#[from] Rejection),
}

impl From<InstallError> for UpdateError {
    fn from(_: InstallError) -> Self {
        Self::Interrupted
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    Timeout,
    UncertainEffect,
    LostQuorum,
    Cancelled,
}

impl Blocker {
    const fn reason(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::UncertainEffect => "uncertain effect",
            Self::LostQuorum => "lost quorum",
            Self::Cancelled => "cancel",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Drain {
    #[default]
    Quiet,
    Busy,
    Blocked(Blocker),
}

pub trait UpdateHost {
    fn drain(&mut self) -> Drain;
    fn target(&self) -> (String, String);
    fn artifact_kind(&self) -> ArtifactKind {
        ArtifactKind::Desktop
    }
    fn download(&mut self, url: &str) -> Option<Vec<u8>>;
    fn metadata_signed(&self, manifest: &str) -> bool;
    fn platform_signed(&self, payload: &[u8]) -> bool;
    fn free_bytes(&self) -> u64;
    fn reads_current_data(&self, version: &str) -> bool;
    fn restore(&mut self, version: &str) -> bool;
    fn apply(&mut self, version: &str, step: InstallStep<'_>) -> Result<(), InstallError>;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallOwner {
    #[default]
    Direct,
    Brew,
    Winget(String),
    AppStore,
    GooglePlay,
    Unknown,
}

impl InstallOwner {
    fn guidance(&self) -> Option<String> {
        match self {
            Self::Direct => None,
            Self::Brew => Some("brew upgrade orbist".to_owned()),
            Self::Winget(id) => Some(format!("winget upgrade --id {id}")),
            Self::AppStore => Some("App Store".to_owned()),
            Self::GooglePlay => Some("Google Play".to_owned()),
            Self::Unknown => Some("verify install owner".to_owned()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installation {
    pub version: String,
    pub channel: ReleaseChannel,
    pub owner: InstallOwner,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    Available,
    Downloading,
    Verifying,
    Draining,
    Staged,
    Restarting,
    Healthy,
    Admitting,
    Stranded,
}

impl Phase {
    const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking => "checking",
            Self::Available => "available",
            Self::Downloading => "downloading",
            Self::Verifying => "verifying",
            Self::Draining => "draining",
            Self::Staged => "staged",
            Self::Restarting => "restarting",
            Self::Healthy => "healthy",
            Self::Admitting => "admitting",
            Self::Stranded => "stranded",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateState {
    pub installation: Installation,
    pub selected: ReleaseChannel,
    pub automatic: bool,
    pub phase: Phase,
    pub status: Vec<String>,
    pub events: Vec<String>,
    offered: Option<String>,
    target: Option<String>,
    blocked: Vec<String>,
    pub rollout: Vec<String>,
    absent: Vec<String>,
    pub history: Vec<Upgrade>,
}

impl UpdateState {
    pub fn needs_manual_recovery(journal: &impl Durable) -> Result<bool, ReplicaError> {
        Ok(journal::scan::<Self>(journal, &key(""))?
            .iter()
            .any(|state| state.phase == Phase::Stranded))
    }

    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.events.push(phase.name().to_owned());
    }

    fn reject(&mut self, message: &str) {
        self.phase = Phase::Idle;
        self.status = vec![message.to_owned()];
    }

    #[must_use]
    pub const fn admits(&self) -> bool {
        !matches!(
            self.phase,
            Phase::Draining | Phase::Staged | Phase::Restarting | Phase::Healthy | Phase::Stranded
        )
    }

    #[must_use]
    pub fn places(&self, member: &str) -> bool {
        self.admits() && !self.absent.iter().any(|absent| absent == member)
    }

    fn defer(&mut self, blocker: Blocker) {
        self.phase = Phase::Idle;
        self.target = None;
        self.status = vec!["deferred".to_owned(), blocker.reason().to_owned()];
    }

    fn manifest(&self) -> Result<Option<ReleaseManifest>, UpdateError> {
        Ok(self
            .offered
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?)
    }

    fn targeted(&self) -> Result<Option<ReleaseManifest>, UpdateError> {
        Ok(self
            .target
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?)
    }

    fn check(&mut self) -> bool {
        if !self.admits() {
            return false;
        }
        let retries = self.manifest().ok().flatten();
        if retries.is_some_and(|offered| self.blocked.contains(&offered.version)) {
            return false;
        }
        self.enter(Phase::Checking);
        if let Some(guidance) = self.installation.owner.guidance() {
            self.status = vec![guidance];
            return false;
        }
        let Some(offered) = self
            .manifest()
            .ok()
            .flatten()
            .filter(|offered| offered.eligible(&self.installation.version, self.selected))
        else {
            self.status = vec!["current".to_owned()];
            return false;
        };
        self.enter(Phase::Available);
        let automatic = if self.automatic { "on" } else { "off" };
        self.status = vec![
            "available".to_owned(),
            offered.version,
            format!("auto {automatic}"),
        ];
        true
    }
}

fn key(name: &str) -> String {
    format!("updates/machine/{name}")
}

fn load(journal: &impl Durable, name: &str) -> Result<UpdateState, ReplicaError> {
    Ok(journal::read(journal, &key(name))?.unwrap_or_default())
}

fn save(journal: &mut impl Durable, name: &str, machine: &UpdateState) -> Result<(), UpdateError> {
    Ok(journal.record(&[journal::put(key(name), machine)?])?)
}

pub fn update_state(journal: &impl Durable, name: &str) -> Result<UpdateState, ReplicaError> {
    load(journal, name)
}

pub fn register_install(
    journal: &mut impl Durable,
    name: &str,
    installation: Installation,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    machine.selected = installation.channel;
    machine.installation = installation;
    if machine.events.is_empty() {
        machine.enter(Phase::Idle);
    }
    save(journal, name, &machine)
}

pub fn offer_release(
    journal: &mut impl Durable,
    name: &str,
    manifest: &str,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    machine.offered = Some(manifest.to_owned());
    if machine.phase == Phase::Available {
        machine.phase = Phase::Idle;
    }
    save(journal, name, &machine)
}

pub fn select_channel(
    journal: &mut impl Durable,
    name: &str,
    channel: ReleaseChannel,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    if machine.selected != channel && machine.phase == Phase::Available {
        machine.phase = Phase::Idle;
        machine.status.clear();
    }
    machine.selected = channel;
    save(journal, name, &machine)
}

pub fn set_automatic(
    journal: &mut impl Durable,
    name: &str,
    automatic: bool,
) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    machine.automatic = automatic;
    save(journal, name, &machine)
}

pub fn check_updates(journal: &mut impl Durable, name: &str) -> Result<(), UpdateError> {
    let mut machine = load(journal, name)?;
    machine.check();
    save(journal, name, &machine)
}
